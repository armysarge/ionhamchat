//! Scripted modems of every supported kind, for tests that link two stations.

use mc_core::profile::ModemTarget;
use mercury_adapter::ModemDriver;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

pub async fn bind_host_ports() -> (tokio::net::TcpListener, tokio::net::TcpListener) {
    use tokio::net::TcpListener;
    let mut tried = Vec::new();
    for _ in 0..32 {
        let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = socket.local_addr().unwrap().port();
        if let Some(next) = port.checked_add(1) {
            if let Ok(data) = TcpListener::bind(("127.0.0.1", next)).await {
                return (socket, data);
            }
        }
        if let Ok(control) = TcpListener::bind(("127.0.0.1", port - 1)).await {
            return (control, socket);
        }
        // Hold failed candidates until another pair is found so the OS cannot
        // hand us the same ephemeral port again.
        tried.push(socket);
    }
    panic!("no adjacent TCP ports");
}

/// One side of a scripted modem: it takes what each kind of modem is sent,
/// and links the two stations.
async fn control(
    listener: tokio::net::TcpListener,
    driver: ModemDriver,
    other: mpsc::Sender<String>,
    mut rx: mpsc::Receiver<String>,
) {
    let data2g = driver == ModemDriver::Data2g;
    let gone = if data2g { "DISCONNECTED NORMAL\r" } else { "DISCONNECTED\r" };
    let (socket, _) = listener.accept().await.unwrap();
    let (read, mut write) = socket.into_split();
    let mut lines = BufReader::new(read).split(b'\r');
    loop {
        let line = tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else { return };
                write.write_all(event.as_bytes()).await.unwrap();
                continue;
            }
            line = lines.next_segment() => line,
        };
        let Ok(Some(line)) = line else { return };
        let cmd = std::str::from_utf8(&line).unwrap();
        let answer = if let Some(calls) = cmd.strip_prefix("CONNECT ") {
            let linked = format!("CONNECTED {calls} 2300\r");
            other.send(linked.clone()).await.unwrap();
            // VARA HF says this of its own encryption, which is not ours.
            let own = if driver == ModemDriver::VaraHf { "UNENCRYPTED LINK\r" } else { "" };
            format!("OK\r{linked}{own}BUFFER 0\r")
        } else if cmd == "DISCONNECT" {
            other.send(gone.into()).await.unwrap();
            format!("OK\r{gone}")
        } else if cmd == "ABORT" && data2g {
            "DISCONNECTED ABORT\rOK\r".into()
        } else if let Some(call) = cmd.strip_prefix("MYCALL ").filter(|_| data2g) {
            format!("OK\rREGISTERED {call}\r")
        } else {
            "OK\r".into()
        };
        write.write_all(answer.as_bytes()).await.unwrap();
    }
}

pub fn target(driver: ModemDriver, port: u16) -> ModemTarget {
    let host = "127.0.0.1".to_string();
    match driver {
        ModemDriver::Mercury => ModemTarget::Existing {
            host,
            control_port: port,
            data_port: port + 1,
            broadcast_port: None,
            telemetry_url: None,
        },
        ModemDriver::Data2g => {
            ModemTarget::Data2g { host, control_port: port, kiss_port: 8100, spectrum: Default::default() }
        }
        ModemDriver::VaraHf => {
            ModemTarget::VaraHf { host, control_port: port, kiss_port: 8100, spectrum: Default::default() }
        }
        ModemDriver::Xara => {
            ModemTarget::Xara { host, control_port: port, kiss_port: 8100, spectrum: Default::default() }
        }
        ModemDriver::Aether => {
            ModemTarget::Aether { host, control_port: port, kiss_port: 8100, spectrum: Default::default() }
        }
    }
}

/// What crossed between two scripted modems, both ways, in order.
pub type Tap = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

/// Something between the stations that changes what passes.
pub type Meddle = fn(&mut Vec<u8>);

/// Two linked modems of one kind that is not Mercury; their control ports.
#[allow(dead_code)]
pub async fn linked(driver: ModemDriver) -> [u16; 2] {
    linked_through(driver, Tap::default(), |_| {}).await
}

/// As [`linked`], with everything on the air heard by `tap` once `meddle` has
/// had it. A new link may follow an ended one.
pub async fn linked_through(driver: ModemDriver, tap: Tap, meddle: Meddle) -> [u16; 2] {
    let ((ca, da), (cb, db)) = (bind_host_ports().await, bind_host_ports().await);
    let ports = [ca.local_addr().unwrap().port(), cb.local_addr().unwrap().port()];
    let ((ta, ra), (tb, rb)) = (mpsc::channel(8), mpsc::channel(8));
    tokio::spawn(control(ca, driver, tb.clone(), ra));
    tokio::spawn(control(cb, driver, ta.clone(), rb));
    tokio::spawn(async move {
        let ((a, _), (b, _)) = tokio::try_join!(da.accept(), db.accept()).unwrap();
        let ((ar, aw), (br, bw)) = (a.into_split(), b.into_split());
        tokio::join!(carry(ar, bw, ta, &tap, meddle), carry(br, aw, tb, &tap, meddle));
    });
    ports
}

/// Carry one way, telling the sender that its buffer filled and drained, as
/// every one of these modems does.
async fn carry(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    sender: mpsc::Sender<String>,
    tap: &Tap,
    meddle: Meddle,
) {
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 4096];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        let mut bytes = buf[..n].to_vec();
        meddle(&mut bytes);
        tap.lock().unwrap().extend_from_slice(&bytes);
        if to.write_all(&bytes).await.is_err() {
            return;
        }
        let _ = sender.send(format!("BUFFER {n}\rBUFFER 0\r")).await;
    }
}
