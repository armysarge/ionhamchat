use crate::profile::{ModemTarget, StationProfile};
use mc_storage::Store;
use mercury_adapter::Endpoint;
use serde::{Deserialize, Serialize};
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::Path;
use std::time::Duration;
use tokio::process::Child;
use tokio::time::Instant;
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ModemLaunch {
    pub executable: String,
    pub args: Vec<String>,
}

fn loopback(host: &str) -> Option<Vec<IpAddr>> {
    if host.eq_ignore_ascii_case("localhost") {
        return Some(vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]);
    }
    let address = host.trim_matches(['[', ']']).parse::<IpAddr>().ok()?;
    address.is_loopback().then(|| vec![address])
}

pub(super) fn key(profile: &StationProfile) -> Option<String> {
    let (host, control, data) = match &profile.modem {
        ModemTarget::Existing { host, control_port, data_port, .. } => (host, *control_port, *data_port),
        ModemTarget::Data2g { host, control_port, .. }
        | ModemTarget::VaraHf { host, control_port, .. }
        | ModemTarget::Xara { host, control_port, .. }
        | ModemTarget::Aether { host, control_port, .. } => (host, *control_port, control_port.checked_add(1)?),
        _ => return None,
    };
    loopback(host)?;
    Some(format!("{}{:?}.{host}:{control}:{data}", prefix(&profile.id), profile.modem.driver()))
}

fn prefix(id: &str) -> String {
    format!("modem.launch.{id}.")
}

pub(super) fn forget(store: &mut Store, id: &str) {
    let prefix = prefix(id);
    let result = store.settings_with_prefix(&prefix).and_then(|rows| {
        for (suffix, _, _) in rows {
            store.delete_setting(&format!("{prefix}{suffix}"))?;
        }
        Ok(())
    });
    if let Err(e) = result {
        tracing::warn!("could not remove modem launch settings: {e}");
    }
}

pub(super) fn validate(launch: &mut ModemLaunch) -> Result<(), &'static str> {
    launch.executable = launch.executable.trim().to_owned();
    let path = Path::new(&launch.executable);
    if !path.is_absolute() || !path.is_file() {
        return Err("Choose an existing modem executable with an absolute path");
    }
    #[cfg(windows)]
    if !path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("exe")) {
        return Err("Choose a Windows .exe file");
    }
    if launch.args.iter().any(|arg| arg.contains('\0')) {
        return Err("Arguments cannot contain null characters");
    }
    Ok(())
}

#[cfg(not(windows))]
fn in_use(addresses: &[IpAddr], port: u16) -> io::Result<bool> {
    for ip in addresses {
        match std::net::TcpListener::bind((*ip, port)) {
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::AddrInUse | ErrorKind::PermissionDenied) => return Ok(true),
            Err(e) if matches!(e.kind(), ErrorKind::AddrNotAvailable | ErrorKind::Unsupported) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(false)
}

#[cfg(windows)]
use windows_tcp::in_use;

#[cfg(windows)]
mod windows_tcp;

/// The endpoint lock is held by the caller. Check for readiness without
/// connecting to either of the modem's single-client host sockets.
pub(super) async fn start(endpoint: &Endpoint, mut launch: ModemLaunch) -> io::Result<Option<Child>> {
    let addresses = loopback(&endpoint.host).ok_or_else(|| io::Error::other("Auto-start requires a local modem"))?;
    let (control, data) = (endpoint.control_port, endpoint.data_port);
    if in_use(&addresses, control)? || in_use(&addresses, data)? {
        return Ok(None);
    }
    validate(&mut launch).map_err(io::Error::other)?;
    let executable = Path::new(&launch.executable);
    let mut command = mercury_adapter::child::command(executable);
    command.args(&launch.args);
    if let Some(folder) = executable.parent() {
        command.current_dir(folder);
    }
    let mut child = mercury_adapter::child::spawn(&mut command)?;
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        if let Some(status) = child.try_wait()? {
            return Err(io::Error::other(format!("Modem exited during startup ({status})")));
        }
        if in_use(&addresses, control)? && in_use(&addresses, data)? {
            return Ok(Some(child));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(ErrorKind::TimedOut, format!("Modem did not open ports {control} and {data}")));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_existing_listener_prevents_a_duplicate_launch() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let control_port = listener.local_addr().unwrap().port();
        let endpoint = Endpoint { host: "127.0.0.1".into(), control_port, data_port: 1 };
        let missing = ModemLaunch { executable: "missing".into(), args: vec![] };
        assert!(start(&endpoint, missing).await.unwrap().is_none());
    }
}
