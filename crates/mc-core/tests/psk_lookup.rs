//! PSK spots: the lookup of where a heard station was received. The service
//! talks to a local fake of PSK Reporter's query host, never to the internet.

use mc_core::app::{spawn_app, AppCommand, AppError, AppHandle, AppOptions, CommandOk};
use mc_storage::Store;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SAMPLE: &str = "<receptionReports><receptionReport receiverCallsign=\"KB1MBX\" receiverLocator=\"FN42hn\" senderCallsign=\"N1DQ\" frequency=14070987 flowStartSeconds=1765800000 /></receptionReports>";

/// A one-thread HTTP server: counts requests, keeps the last request's head, answers `body`.
struct Fake {
    port: u16,
    hits: Arc<AtomicUsize>,
    last: Arc<Mutex<String>>,
}

fn serve(body: Vec<u8>) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let last = Arc::new(Mutex::new(String::new()));
    let (h, l) = (hits.clone(), last.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut s) = stream else { continue };
            h.fetch_add(1, Ordering::SeqCst);
            let head = read_head(&mut s);
            *l.lock().unwrap() = head;
            let _ = s.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = s.write_all(&body);
        }
    });
    Fake { port, hits, last }
}

fn read_head(s: &mut TcpStream) -> String {
    let mut buf = Vec::new();
    let mut b = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).unwrap_or(0) == 0 {
            break;
        }
        buf.push(b[0]);
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn app(fake: &Fake) -> AppHandle {
    spawn_app(
        Store::open_in_memory().unwrap(),
        AppOptions { psk_query_base: Some(format!("http://127.0.0.1:{}", fake.port)), ..AppOptions::default() },
    )
}

async fn lookup_on(h: &AppHandle) {
    h.call(AppCommand::SetPskLookup { on: true }).await.unwrap();
}

async fn spots(h: &AppHandle, call: &str) -> Result<(Vec<mc_core::psk_query::PskSpot>, u64), AppError> {
    match h.call(AppCommand::PskSpots { callsign: call.into() }).await? {
        CommandOk::PskSpots { spots, age_secs } => Ok((spots, age_secs)),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lookup_is_off_by_default_and_never_reaches_the_network() {
    let fake = serve(SAMPLE.into());
    let h = app(&fake);
    match spots(&h, "N1DQ").await {
        Err(AppError::Refused { reason, .. }) => assert_eq!(reason, "psk.lookupOff"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(fake.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lookup_returns_the_spots_and_sends_nothing_personal() {
    let fake = serve(SAMPLE.into());
    let h = app(&fake);
    lookup_on(&h).await;
    let (list, age) = spots(&h, "n1dq").await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].receiver_callsign, "KB1MBX");
    assert_eq!(list[0].band.as_deref(), Some("20m"));
    assert_eq!(age, 0);
    let head = fake.last.lock().unwrap().clone();
    assert!(
        head.starts_with("GET /query?senderCallsign=N1DQ&flowStartSeconds=-86400&rronly=1&noactive=1&rptlimit=500 "),
        "{head}"
    );
    assert!(!head.to_lowercase().contains("appcontact"), "{head}");
    assert!(!head.contains('@'), "no email address in the request: {head}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_lookup_within_five_minutes_comes_from_the_cache() {
    let fake = serve(SAMPLE.into());
    let h = app(&fake);
    lookup_on(&h).await;
    spots(&h, "N1DQ").await.unwrap();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let (list, age) = spots(&h, "N1DQ").await.unwrap();
    assert_eq!(list.len(), 1);
    assert!(age >= 1, "age {age}");
    assert_eq!(fake.hits.load(Ordering::SeqCst), 1);
    // Another callsign is another request.
    spots(&h, "K1ABC").await.unwrap();
    assert_eq!(fake.hits.load(Ordering::SeqCst), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_callsign_is_refused_without_a_request() {
    let fake = serve(SAMPLE.into());
    let h = app(&fake);
    lookup_on(&h).await;
    for bad in ["", "A&B=1", "a b", "ABCDEFGHIJKLM"] {
        assert!(matches!(spots(&h, bad).await, Err(AppError::Validation { .. })), "{bad:?}");
    }
    assert_eq!(fake.hits.load(Ordering::SeqCst), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_reply_is_an_error_not_unbounded_memory() {
    let fake = serve(vec![b'x'; 2 * 1024 * 1024]);
    let h = app(&fake);
    lookup_on(&h).await;
    match spots(&h, "N1DQ").await {
        Err(AppError::Internal { message }) => {
            assert!(message.contains("too large") || message.contains("could not be read"), "{message}")
        }
        other => panic!("expected an error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unreachable_host_is_an_error() {
    // A server that takes the connection and hangs up: the same "could not be reached"
    // outcome as a refused connection, with no guessing at which port is free.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            drop(stream);
        }
    });
    let h = spawn_app(
        Store::open_in_memory().unwrap(),
        AppOptions { psk_query_base: Some(format!("http://127.0.0.1:{port}")), ..AppOptions::default() },
    );
    lookup_on(&h).await;
    match spots(&h, "N1DQ").await {
        Err(AppError::Internal { message }) => assert!(message.contains("could not be reached"), "{message}"),
        other => panic!("expected an error, got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_snapshot_says_whether_lookup_is_on() {
    let fake = serve(SAMPLE.into());
    let h = app(&fake);
    let on = |r: CommandOk| match r {
        CommandOk::Snapshot(s) => s.psk.lookup_on,
        other => panic!("unexpected {other:?}"),
    };
    assert!(!on(h.call(AppCommand::Snapshot).await.unwrap()));
    lookup_on(&h).await;
    assert!(on(h.call(AppCommand::Snapshot).await.unwrap()));
}
