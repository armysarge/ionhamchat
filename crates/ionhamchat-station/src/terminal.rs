//! The commands typed in a terminal, on the computer itself or over SSH. They
//! ask the running station (control.rs) and print its answer.

use crate::control::{self, Request};
use crate::service::{bundle, data_root, Outcome};
use mc_remote::policy::Role;
use serde_json::Value;
use std::io::{IsTerminal, Write};
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixStream;

const HELP: &str = "\
An IonHamChat station without a window. You use it from another computer:
in IonHamChat there, open Settings, Remote access, Connect to a station.

  ionhamchat-station pair                 add a device: shows the code and asks you
  ionhamchat-station status               what the station's network service is doing
  ionhamchat-station devices              the devices that may use this station
  ionhamchat-station level NAME LEVEL     what a device may do: view, operate or settings
  ionhamchat-station remove NAME          a device may no longer use this station
  ionhamchat-station by-itself on|off     go on with nobody connected: answer calls, send
                                          beacons, call for queued messages (off at first)
  ionhamchat-station port NUMBER          answer on another port
  ionhamchat-station run                  the station itself, as the system starts it
  ionhamchat-station --version

Start it now, and each time you sign in:
  systemctl --user enable --now ionhamchat-station
Also start it with the computer, before anybody signs in:
  sudo loginctl enable-linger $USER
";

pub async fn run(args: &[&str]) -> Outcome {
    match args {
        [] | ["help" | "--help" | "-h"] => {
            print!("{HELP}");
            Ok(())
        }
        ["--version" | "-V"] => version(),
        ["status"] => {
            let mut s = Station::reach().await?;
            print!("{}", status(&s.ask(&Request::Status).await?));
            Ok(())
        }
        ["devices"] => {
            let mut s = Station::reach().await?;
            print!("{}", devices(&s.ask(&Request::Status).await?));
            Ok(())
        }
        ["pair"] => pair().await,
        ["remove", name] => {
            let mut s = Station::reach().await?;
            let (id, name) = find(&s.ask(&Request::Status).await?, name)?;
            s.ask(&Request::Remove { id }).await?;
            println!("{name} can no longer use this station.");
            Ok(())
        }
        ["level", name, level] => {
            let role = role(level).ok_or("the level is view, operate or settings")?;
            let mut s = Station::reach().await?;
            let (id, name) = find(&s.ask(&Request::Status).await?, name)?;
            s.ask(&Request::Level { id, role }).await?;
            println!("{name} may now {}.", may(role));
            Ok(())
        }
        ["by-itself", choice @ ("on" | "off")] => {
            let mut s = Station::reach().await?;
            let now = s.ask(&Request::ByItself { on: *choice == "on" }).await?;
            print!("{}", status(&now));
            Ok(())
        }
        ["port", number] => {
            let port = number.parse().map_err(|_| "the port is a number".to_string())?;
            let mut s = Station::reach().await?;
            print!("{}", status(&s.ask(&Request::Port { port }).await?));
            Ok(())
        }
        _ => Err("that is not a command. Type: ionhamchat-station help".into()),
    }
}

fn version() -> Outcome {
    println!("IonHamChat station {}", env!("CARGO_PKG_VERSION"));
    let Some(b) = bundle() else {
        println!("bundle: none");
        return Ok(());
    };
    let v = b.versions();
    println!("Mercury {}\nHamlib {}", v.mercury, v.hamlib);
    b.verify_all().map_err(|e| format!("the built-in modem is not as it was made: {e}"))?;
    println!("bundle: verified ({} files)", b.manifest_names().count());
    Ok(())
}

struct Station {
    read: BufReader<OwnedReadHalf>,
    write: OwnedWriteHalf,
}

impl Station {
    async fn reach() -> Result<Self, String> {
        let path = control::path(&data_root()?);
        let socket = UnixStream::connect(&path).await.map_err(|_| {
            "the station is not running for this user. Start it with: \
             systemctl --user enable --now ionhamchat-station"
                .to_string()
        })?;
        let (read, write) = socket.into_split();
        Ok(Station { read: BufReader::new(read), write })
    }

    async fn ask(&mut self, request: &Request) -> Result<Value, String> {
        let gone = || "the station stopped answering".to_string();
        let line = serde_json::to_string(request).map_err(|e| e.to_string())? + "\n";
        self.write.write_all(line.as_bytes()).await.map_err(|_| gone())?;
        let answer = control::next_line(&mut self.read).await.ok().flatten().ok_or_else(gone)?;
        let answer: Value = serde_json::from_str(&answer).map_err(|_| gone())?;
        match answer["error"].as_str() {
            // The service's own trouble comes with its state.
            Some(e) if answer.get("on").is_none() => Err(e.to_string()),
            _ => Ok(answer),
        }
    }
}

fn role(word: &str) -> Option<Role> {
    match word {
        "view" => Some(Role::View),
        "operate" => Some(Role::Operate),
        "settings" => Some(Role::Settings),
        _ => None,
    }
}

fn may(role: Role) -> &'static str {
    match role {
        Role::View => "only look",
        Role::Operate => "operate the station",
        Role::Settings => "operate the station and change its settings",
    }
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn listed(v: &Value) -> impl Iterator<Item = &Value> {
    v["devices"].as_array().into_iter().flatten()
}

/// The device called `name`, or whose id starts so when two have one name.
fn find(v: &Value, name: &str) -> Result<(String, String), String> {
    let of = |d: &Value| (text(&d["id"]).to_string(), text(&d["name"]).to_string());
    let called: Vec<_> = listed(v).filter(|d| text(&d["name"]).eq_ignore_ascii_case(name)).map(of).collect();
    let by_id = || listed(v).filter(|d| name.len() >= 6 && text(&d["id"]).starts_with(name)).map(of).collect();
    let found: Vec<_> = if called.is_empty() { by_id() } else { called };
    match &found[..] {
        [one] => Ok(one.clone()),
        [] => Err(format!("no device is called {name}. See: ionhamchat-station devices")),
        more => {
            let ids: Vec<&str> = more.iter().map(|(id, _)| &id[..id.len().min(8)]).collect();
            Err(format!("{} devices are called {name}. Use one of these instead: {}", more.len(), ids.join(", ")))
        }
    }
}

fn devices(v: &Value) -> String {
    let connected = |id: &Value| v["connected"].as_array().is_some_and(|c| c.contains(id));
    let line = |d: &Value| {
        let role = role(text(&d["role"])).map(may).unwrap_or_default();
        let last = match d["lastUtc"].as_str() {
            _ if connected(&d["id"]) => "connected now".into(),
            Some(at) => format!("last connected {at}"),
            None => "never connected".into(),
        };
        format!("{}: may {role}, {last}\n", text(&d["name"]))
    };
    let all: String = listed(v).map(line).collect();
    if all.is_empty() {
        "No device may use this station yet. To add one: ionhamchat-station pair\n".into()
    } else {
        all
    }
}

fn status(v: &Value) -> String {
    let hosts: Vec<&str> = v["hosts"].as_array().into_iter().flatten().map(text).collect();
    let service = match v["error"].as_str() {
        Some(e) => format!("The network service did not start: {e}\n"),
        None => format!("The station answers on port {} at {}\n", v["port"], hosts.join(", ")),
    };
    let alone = if v["byItself"] == true {
        "With nobody connected it goes on: it answers calls and sends beacons as set\n"
    } else {
        "With nobody connected it answers no calls and sends no beacons\n"
    };
    format!("{service}{alone}{}", devices(v))
}

/// The QR code for a terminal: two rows a line, dark on light whatever the
/// terminal's own colours are, with the light edge that a camera needs.
fn qr(rows: &[&[u8]]) -> String {
    const EDGE: usize = 2;
    let side = rows.len() + 2 * EDGE;
    let dark = |y: usize, x: usize| {
        let at = |i: usize| i.checked_sub(EDGE);
        at(y).zip(at(x)).and_then(|(y, x)| rows.get(y)?.get(x)).is_some_and(|c| *c == b'1')
    };
    let mut out = String::new();
    for y in (0..side).step_by(2) {
        out.push_str("\x1b[38;5;16;48;5;231m");
        for x in 0..side {
            out.push(match (dark(y, x), dark(y + 1, x)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push_str("\x1b[0m\n");
    }
    out
}

/// What is typed, a line at a time. A thread of its own: a terminal cannot be
/// waited for together with something else.
fn typed() -> tokio::sync::mpsc::Receiver<String> {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    rx
}

fn prompt(text: &str) {
    print!("{text}");
    let _ = std::io::stdout().flush();
}

async fn pair() -> Outcome {
    let mut station = Station::reach().await?;
    let shown = station.ask(&Request::Pair).await?;
    let code = &shown["code"];
    if std::io::stdout().is_terminal() {
        let rows: Vec<&[u8]> = code["qr"].as_array().into_iter().flatten().map(|r| text(r).as_bytes()).collect();
        println!("{}", qr(&rows));
    }
    println!("On the other device, choose Connect to a station and scan this code, or paste it as text:\n");
    println!("{}\n", text(&code["text"]));
    println!("It works once, for five minutes. Do not show or send it to anyone else.");
    println!("Waiting for the device. Ctrl+C stops.");

    let mut typed = typed();
    let asking = loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let now = station.ask(&Request::Status).await?;
        if !now["asking"].is_null() {
            break now["asking"].clone();
        }
        if now["code"].is_null() {
            return Err("no device came in time. Type the command again for a new code".into());
        }
    };
    let name = text(&asking["name"]).to_string();
    // Typed before the question was there: not an answer to it.
    while typed.try_recv().is_ok() {}
    println!("\n{name}, at {}, wants to use this station. It may:", text(&asking["address"]));
    println!("  1  only look\n  2  operate the station\n  3  operate it and change its settings (needed to set it up)");
    prompt("Type 1, 2 or 3 to allow it. Anything else is no: ");
    let answer = loop {
        tokio::select! {
            line = typed.recv() => break line.unwrap_or_default(),
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        if station.ask(&Request::Status).await?["asking"]["id"] != asking["id"] {
            println!();
            return Err(format!("{name} is no longer asking"));
        }
    };
    let role = match answer.trim() {
        "1" => Some(Role::View),
        "2" => Some(Role::Operate),
        "3" => Some(Role::Settings),
        _ => None,
    };
    station.ask(&Request::Answer { id: text(&asking["id"]).into(), role }).await?;
    match role {
        Some(r) => println!("{name} may now {}.", may(r)),
        None => println!("{name} was not let in."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_device_is_found_by_its_name_or_its_id() {
        let v = json!({ "devices": [
            { "id": "aaaaaa11", "name": "Laptop" }, { "id": "bbbbbb22", "name": "Phone" },
            { "id": "cccccc33", "name": "Phone" },
        ] });
        assert_eq!(find(&v, "laptop").unwrap().0, "aaaaaa11");
        assert!(find(&v, "Phone").unwrap_err().contains("bbbbbb22, cccccc33"));
        assert_eq!(find(&v, "cccccc33").unwrap().1, "Phone");
        assert!(find(&v, "Tablet").is_err() && find(&v, "").is_err());
    }

    #[test]
    fn the_status_says_what_happens_with_nobody_connected() {
        let mut v = json!({ "on": true, "port": 47810, "hosts": ["192.168.1.9"], "error": null, "byItself": false,
            "connected": ["a"], "devices": [{ "id": "a", "name": "Phone", "role": "view", "lastUtc": null }] });
        let s = status(&v);
        assert!(s.contains("port 47810 at 192.168.1.9") && s.contains("sends no beacons"), "{s}");
        assert!(s.contains("Phone: may only look, connected now"), "{s}");
        v["byItself"] = true.into();
        v["error"] = "port 47810 cannot be opened".into();
        assert!(status(&v).contains("cannot be opened") && status(&v).contains("it goes on"));
    }

    #[test]
    fn the_qr_code_keeps_its_light_edge() {
        let drawn = qr(&[b"10", b"01"]);
        let lines: Vec<&str> = drawn.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("      ") && lines[1].contains("  ▀▄  "), "{drawn}");
    }
}
