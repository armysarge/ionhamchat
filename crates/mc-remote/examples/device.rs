//! A device on the command line, to try a station by hand or in the lab.
//!
//!     cargo run -p mc-remote --example device -- <key file> <pairing code> [address]
//!
//! It makes its key, pairs (say yes at the station), connects, prints what the
//! station is doing, and then each event for ten seconds.

use mc_core::app::AppCommand;
use mc_remote::client::{pair, Client, ClientEvent};
use mc_remote::{keys::Identity, pairing::Code};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(key), Some(code)) = (args.next(), args.next()) else {
        return Err("usage: device <key file> <pairing code> [address]".into());
    };
    let me = Identity::load_or_create(key.as_ref())?;
    let mut code = Code::parse(&code)?;
    if let Some(address) = args.next() {
        code.hosts = vec![address];
    }
    println!("pairing with {} on port {}", code.hosts.join(", "), code.port);
    let app = env!("CARGO_PKG_VERSION");
    let (station, role) = pair(&me, &code, "Command line", app).await?;
    println!("paired: {role:?}");
    let (client, mut events) = Client::connect(&me, &station, app).await?;
    let s = client.call(&AppCommand::Snapshot).await?;
    println!("connected to version {}: modem {}, receive only {}", client.welcome.app, s["modem"], s["receiveOnly"]);
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(e) = events.recv().await {
            if let ClientEvent::App(e) = e {
                println!("event {}: {}", e["seq"], e["event"]["type"]);
            }
        }
    })
    .await;
    Ok(())
}
