//! The program as it is used: started as a service, a device paired from the
//! terminal, the station set up from that device, and stopped by the system.
#![cfg(all(target_os = "linux", feature = "simulator"))]

use mc_core::app::AppCommand;
use mc_core::profile::StationProfile;
use mc_remote::client::{pair, Client, KnownStation};
use mc_remote::keys::Identity;
use mc_remote::pairing::Code;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout, Instant};

const WITHIN: Duration = Duration::from_secs(30);

fn program(home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ionhamchat-station"));
    c.args(args).env("HOME", home).env_remove("XDG_DATA_HOME").env_remove("MC_DATA_DIR");
    c.env("MC_PSK_ENDPOINT", "off").stdin(Stdio::null()).kill_on_drop(true);
    c
}

async fn says(home: &Path, args: &[&str]) -> Output {
    timeout(WITHIN, program(home, args).output()).await.expect("an answer").unwrap()
}

fn out(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// Started, and ready to be asked.
async fn start(home: &Path) -> Child {
    let mut c = program(home, &["run"]).stdout(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(c.stdout.take().unwrap()).lines();
    let first = timeout(WITHIN, lines.next_line()).await.expect("started").unwrap().unwrap();
    assert!(first.contains("answers on port"), "{first}");
    let end = Instant::now() + WITHIN;
    while !says(home, &["status"]).await.status.success() {
        assert!(Instant::now() < end, "no control socket");
    }
    c
}

async fn stop(mut c: Child) {
    let pid = c.id().unwrap().to_string();
    assert!(std::process::Command::new("kill").arg(pid).status().unwrap().success());
    assert!(timeout(WITHIN, c.wait()).await.expect("it stops").unwrap().success());
}

async fn listens(c: &Client, on: bool) {
    let end = Instant::now() + WITHIN;
    while c.call(&AppCommand::Snapshot).await.unwrap()["listening"] != on {
        assert!(Instant::now() < end, "listening is not {on}");
        sleep(Duration::from_millis(100)).await;
    }
}

/// Pair from the terminal, answering `typed`.
async fn paired(home: &Path, key: &Identity, typed: &str) -> (Option<KnownStation>, String) {
    let mut p = program(home, &["pair"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut out = BufReader::new(p.stdout.take().unwrap());
    let mut line = String::new();
    while !line.starts_with("IONHAM") {
        line.clear();
        assert!(timeout(WITHIN, out.read_line(&mut line)).await.expect("the code").unwrap() > 0);
    }
    let mut code = Code::parse(line.trim()).unwrap();
    code.hosts = vec!["127.0.0.1".into()];
    let terminal = async {
        let mut seen = Vec::new();
        while !String::from_utf8_lossy(&seen).contains("Type 1, 2 or 3") {
            assert!(timeout(WITHIN, out.read_buf(&mut seen)).await.expect("the question").unwrap() > 0);
        }
        p.stdin.take().unwrap().write_all(typed.as_bytes()).await.unwrap();
        out.read_to_end(&mut seen).await.unwrap();
        String::from_utf8_lossy(&seen).into_owned()
    };
    let (r, seen) = tokio::join!(pair(key, &code, "Laptop", "test"), terminal);
    (r.ok().map(|(station, _)| station), seen)
}

#[tokio::test]
async fn a_station_without_a_window_is_paired_set_up_and_used() {
    let home = tempfile::tempdir().unwrap();
    let home = home.path();
    let no = says(home, &["status"]).await;
    assert!(!no.status.success() && out(&no).contains("not running"), "{}", out(&no));

    // A port of its own, as another station may run on this computer.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let remote = home.join(".local/share/ionhamchat-station/remote");
    std::fs::create_dir_all(&remote).unwrap();
    std::fs::write(remote.join("settings.json"), format!("{{\"port\":{port}}}")).unwrap();
    let service = start(home).await;
    let s = out(&says(home, &["status"]).await);
    assert!(s.contains(&port.to_string()) && s.contains("answers no calls") && s.contains("No device"), "{s}");

    // No is no; then a yes with the level that sets it up.
    let key = Identity::generate().unwrap();
    let (none, seen) = paired(home, &key, "\n").await;
    assert!(none.is_none() && seen.contains("not let in"), "{seen}");
    let (known, seen) = paired(home, &key, "3\n").await;
    assert!(seen.contains("change its settings."), "{seen}");
    let known = known.unwrap();

    let (c, _events) = Client::connect(&key, &known, "test").await.unwrap();
    let profile = StationProfile::new_simulator("ZS6ABC");
    let saved = c.call(&AppCommand::SaveProfile { profile }).await.unwrap();
    let id = saved["id"].as_str().unwrap().to_string();
    c.call(&AppCommand::SelectProfile { id: Some(id) }).await.unwrap();
    listens(&c, true).await;
    let s = out(&says(home, &["devices"]).await);
    assert!(s.contains("Laptop") && s.contains("connected now"), "{s}");
    drop(c);

    // Allowed to go on by itself, and that is kept.
    let s = out(&says(home, &["by-itself", "on"]).await);
    assert!(s.contains("it goes on"), "{s}");
    stop(service).await;
    let service = start(home).await;
    let s = out(&says(home, &["status"]).await);
    assert!(s.contains("it goes on") && s.contains("Laptop"), "{s}");

    // Only one at a time in this folder.
    let second = says(home, &["run"]).await;
    assert!(!second.status.success(), "{}", out(&second));
    assert!(says(home, &["status"]).await.status.success(), "the first one still answers");

    assert!(says(home, &["level", "Laptop", "view"]).await.status.success());
    let (c, _events) = Client::connect(&key, &known, "test").await.unwrap();
    assert!(c.call(&AppCommand::SendCq).await.is_err());
    drop(c);
    assert!(says(home, &["remove", "laptop"]).await.status.success());
    assert!(Client::connect(&key, &known, "test").await.is_err());
    stop(service).await;
}
