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
            format!("OK\r{linked}BUFFER 0\r")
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

/// Two linked modems of one kind that is not Mercury; their control ports.
pub async fn linked(driver: ModemDriver) -> [u16; 2] {
    let ((ca, da), (cb, db)) = (bind_host_ports().await, bind_host_ports().await);
    let ports = [ca.local_addr().unwrap().port(), cb.local_addr().unwrap().port()];
    let ((ta, ra), (tb, rb)) = (mpsc::channel(8), mpsc::channel(8));
    tokio::spawn(control(ca, driver, tb, ra));
    tokio::spawn(control(cb, driver, ta, rb));
    tokio::spawn(async move {
        let ((mut a, _), (mut b, _)) = tokio::try_join!(da.accept(), db.accept()).unwrap();
        let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
    });
    ports
}
