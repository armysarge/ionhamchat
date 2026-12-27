//! Station profiles (SET-01, SET-03): who the station is and which modem it
//! uses. `validate` returns the normalised profile or every field error at
//! once, worded for the operator. A stored listen preference never arms
//! transmission by itself (RF-02): the app asks before `LISTEN ON`.

use mc_storage::ProfileRow;
use mch_protocol::beacon::{normalise_grid, valid_grid};
use mercury_adapter::Callsign;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct StationProfile {
    pub id: String,
    pub callsign: String,
    pub name: Option<String>,
    pub grid: Option<String>,
    pub modem: ModemTarget,
    pub lab: bool,
    pub receive_only: bool,
    /// Station information (CHT-06): optional, each within its M3c B10 limit
    /// in bytes (QTH, rig and antenna 48, power 16, email 254, about 256),
    /// inserted into drafts by macro tags, and shared only as the operator
    /// chooses (B6); the email only by its own command.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub qth: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub rig: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub power: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub antenna: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub email: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub about: Option<String>,
}

/// The KISS port Data2G, VARA HF, XARA and Aether HF open unless told otherwise.
pub const KISS_PORT: u16 = 8100;

fn kiss_port() -> u16 {
    KISS_PORT
}

/// Where the spectrum and waterfall come from with Data2G, VARA HF, XARA or
/// Aether HF.
/// Mercury sends its own with its telemetry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "from", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SpectrumSource {
    /// Made from the sound input that the modem itself is using, found while
    /// it runs on this computer.
    #[default]
    Auto,
    /// None is shown.
    Off,
    /// The modem's own, from its web page on this port (XARA only).
    Modem { port: u16 },
    /// Made from this sound input of this computer: the one the modem hears
    /// the radio on.
    Input { name: String },
}

impl SpectrumSource {
    /// XARA's Windows and Linux apps always serve their page here.
    fn xara() -> SpectrumSource {
        SpectrumSource::Modem { port: mercury_adapter::xara_page::PORT }
    }

    /// As kept in the profile's `telemetry_url`, which these modems have no
    /// other use for.
    fn to_column(&self) -> String {
        match self {
            SpectrumSource::Auto => "auto".into(),
            SpectrumSource::Off => "off".into(),
            SpectrumSource::Modem { port } => format!("modem:{port}"),
            SpectrumSource::Input { name } => format!("input:{name}"),
        }
    }

    /// `None` when nothing (or nothing known) is kept: the modem's default.
    fn from_column(text: Option<&str>) -> Option<SpectrumSource> {
        match text?.split_once(':') {
            None if text == Some("auto") => Some(SpectrumSource::Auto),
            None => (text == Some("off")).then_some(SpectrumSource::Off),
            Some(("modem", port)) => port.parse().ok().map(|port| SpectrumSource::Modem { port }),
            Some(("input", name)) => Some(SpectrumSource::Input { name: name.into() }),
            Some(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum ModemTarget {
    /// External Data2G uses the port immediately after control for data, and
    /// its KISS port for beacons and broadcasts, as do the next three.
    Data2g {
        host: String,
        control_port: u16,
        #[serde(default = "kiss_port")]
        kiss_port: u16,
        #[serde(default)]
        spectrum: SpectrumSource,
    },
    /// External VARA HF also uses the port immediately after control for data.
    VaraHf {
        host: String,
        control_port: u16,
        #[serde(default = "kiss_port")]
        kiss_port: u16,
        #[serde(default)]
        spectrum: SpectrumSource,
    },
    /// External XARA in HF mode. Data uses the port immediately after control.
    Xara {
        host: String,
        control_port: u16,
        #[serde(default = "kiss_port")]
        kiss_port: u16,
        #[serde(default = "SpectrumSource::xara")]
        spectrum: SpectrumSource,
    },
    /// External Aether HF. Data uses the port immediately after control.
    Aether {
        host: String,
        control_port: u16,
        #[serde(default = "kiss_port")]
        kiss_port: u16,
        #[serde(default)]
        spectrum: SpectrumSource,
    },
    /// A Mercury the operator runs (SET-03).
    Existing {
        host: String,
        control_port: u16,
        data_port: u16,
        broadcast_port: Option<u16>,
        telemetry_url: Option<String>,
    },
    /// The in-process simulator: no audio, no RF (M1).
    Simulator,
    /// The Mercury and rigctld shipped inside IonHamChat, started and stopped
    /// by it, on this computer only (M5 §5.1).
    BuiltIn { ports: BuiltInPorts },
}

/// A built-in modem's ports on 127.0.0.1 (M5 §5.1). Mercury's data port is
/// `control + 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct BuiltInPorts {
    pub control: u16,
    pub broadcast: u16,
    pub ui: u16,
    pub rigctld: u16,
}

impl Default for BuiltInPorts {
    fn default() -> Self {
        BuiltInPorts { control: 8300, broadcast: 8100, ui: 10000, rigctld: 4532 }
    }
}

impl BuiltInPorts {
    /// Every port the built-in modem listens on, with its field name.
    pub fn all(&self) -> [(&'static str, u16); 5] {
        [
            ("controlPort", self.control),
            ("dataPort", self.control.wrapping_add(1)),
            ("broadcastPort", self.broadcast),
            ("uiPort", self.ui),
            ("rigctldPort", self.rigctld),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

fn err(field: &str, message: &str) -> FieldError {
    FieldError { field: field.into(), message: message.into() }
}

const NAME_MAX: usize = 64;
/// Most bytes in each station-information field: the limits of what a
/// station-info answer may carry (M3c B10).
fn info_max(field: &str) -> usize {
    match field {
        "qth" | "rig" | "antenna" => 48,
        "power" => 16,
        "email" => 254,
        "about" => 256,
        _ => 128,
    }
}
const HOST_MAX: usize = 253;
const TELEMETRY_URL_MAX: usize = 256;
/// The longest name of a sound input, as the system lists it.
const INPUT_NAME_MAX: usize = 256;

/// Why a (trimmed, non-empty) telemetry address is refused, if it is: it must
/// be exactly `ws://host:port/path` (Mercury's plain WebSocket; no TLS, no
/// credentials), at most 256 characters.
fn telemetry_url_error(url: &str) -> Option<&'static str> {
    const SHAPE: &str = "Use ws://host:port/path, e.g. ws://127.0.0.1:10000/websocket";
    if url.chars().count() > TELEMETRY_URL_MAX {
        return Some("At most 256 characters");
    }
    if url.starts_with("wss://") {
        return Some("wss:// (TLS) is not supported: use ws://host:port/path");
    }
    let Some(rest) = url.strip_prefix("ws://") else { return Some(SHAPE) };
    let Some(slash) = rest.find('/') else { return Some(SHAPE) };
    let (authority, path) = rest.split_at(slash);
    let (host_ok, port) = match authority.strip_prefix('[') {
        // An IPv6 literal: [addr]:port.
        Some(v6) => match v6.split_once("]:") {
            Some((addr, port)) => (!addr.is_empty() && addr.bytes().all(|b| b.is_ascii_hexdigit() || b == b':'), port),
            None => return Some(SHAPE),
        },
        // A name or IPv4 address: no credentials, no other punctuation.
        None => match authority.rsplit_once(':') {
            Some((host, port)) => (
                !host.is_empty()
                    && host.len() <= HOST_MAX
                    && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')),
                port,
            ),
            None => return Some(SHAPE),
        },
    };
    let port_ok =
        !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|p| p != 0);
    let path_ok = path.bytes().all(|b| b.is_ascii_graphic());
    if host_ok && port_ok && path_ok {
        None
    } else {
        Some(SHAPE)
    }
}

/// Normalise where the spectrum comes from, and say why it is refused, if it
/// is. `taken`: the modem's other ports.
fn spectrum_error(source: &mut SpectrumSource, xara: bool, taken: [u16; 3]) -> Option<&'static str> {
    match source {
        SpectrumSource::Auto | SpectrumSource::Off => None,
        SpectrumSource::Modem { .. } if !xara => Some("This modem has no spectrum of its own"),
        SpectrumSource::Modem { port: 0 } => Some("Port must be 1–65535"),
        SpectrumSource::Modem { port } => {
            taken.contains(port).then_some("Must differ from the control, data and KISS ports")
        }
        SpectrumSource::Input { name } => {
            *name = name.trim().to_string();
            let bad = name.is_empty() || name.chars().count() > INPUT_NAME_MAX || name.chars().any(char::is_control);
            bad.then_some("Choose a sound input from the list")
        }
    }
}

/// Normalise a station-information field in place (trim; blank means none)
/// and say why it is refused, if it is.
fn station_info(field: &str, value: &mut Option<String>) -> Option<String> {
    *value = value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let v = value.as_deref()?;
    let max = info_max(field);
    if v.len() > max {
        Some(format!("At most {max} bytes"))
    } else if v.chars().any(char::is_control) {
        Some("No control characters".into())
    } else {
        None
    }
}

impl StationProfile {
    /// An existing Mercury on this PC with Mercury's default ports.
    pub fn new_existing(callsign: &str) -> StationProfile {
        StationProfile::new(
            callsign,
            ModemTarget::Existing {
                host: "127.0.0.1".into(),
                control_port: 8300,
                data_port: 8301,
                broadcast_port: Some(8100),
                telemetry_url: None,
            },
        )
    }

    pub fn new_simulator(callsign: &str) -> StationProfile {
        StationProfile::new(callsign, ModemTarget::Simulator)
    }

    /// The built-in Mercury on its default ports (M5 §5.1).
    pub fn new_builtin(callsign: &str) -> StationProfile {
        StationProfile::new(callsign, ModemTarget::BuiltIn { ports: BuiltInPorts::default() })
    }

    fn new(callsign: &str, modem: ModemTarget) -> StationProfile {
        StationProfile {
            id: uuid::Uuid::new_v4().to_string(),
            callsign: callsign.into(),
            name: None,
            grid: None,
            modem,
            lab: false,
            receive_only: false,
            qth: None,
            rig: None,
            power: None,
            antenna: None,
            email: None,
            about: None,
        }
    }

    pub fn validate(&self) -> Result<StationProfile, Vec<FieldError>> {
        let mut errors = Vec::new();
        let mut p = self.clone();
        // A draft from the UI has no id yet: give it one, never store "".
        if p.id.trim().is_empty() {
            p.id = uuid::Uuid::new_v4().to_string();
        }
        // The id is the station's folder name: only a generated one is taken
        // (audit 2 L19), so no `..` or path separator can reach outside it.
        if p.id.len() != 36 || uuid::Uuid::parse_str(&p.id).is_err() {
            errors.push(err("id", "Not a station id"));
        }

        // Edges are trimmed (pasted input); anything inside must be a callsign.
        match Callsign::parse(self.callsign.trim()) {
            Ok(c) => {
                p.callsign = c.as_str().to_string();
                let adapter = p.modem.driver().adapter();
                if p.callsign.len() > adapter.callsign_max() {
                    // Not under "callsign": the setup guide asks for that on another page.
                    errors.push(err(
                        "modemKind",
                        &format!("{} takes callsigns of at most {} characters", adapter.name(), adapter.callsign_max()),
                    ));
                }
            }
            Err(_) => errors.push(err("callsign", "Use 1–15 letters, digits, / or -")),
        }

        p.name = self.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(String::from);
        if p.name.as_ref().is_some_and(|n| n.chars().count() > NAME_MAX) {
            errors.push(err("name", "At most 64 characters"));
        }

        p.grid = match self.grid.as_deref().map(str::trim).filter(|g| !g.is_empty()) {
            Some(g) if valid_grid(g) => Some(normalise_grid(g)),
            Some(_) => {
                errors.push(err("grid", "Use a 4, 6 or 8 character Maidenhead locator"));
                None
            }
            None => None,
        };

        if let ModemTarget::Data2g { control_port, kiss_port, .. }
        | ModemTarget::VaraHf { control_port, kiss_port, .. }
        | ModemTarget::Xara { control_port, kiss_port, .. }
        | ModemTarget::Aether { control_port, kiss_port, .. } = &p.modem
        {
            if matches!(*control_port, 0 | u16::MAX) {
                errors.push(err("controlPort", "Use a control port from 1 to 65534"));
            }
            if *kiss_port == 0 {
                errors.push(err("kissPort", "Port must be 1–65535"));
            } else if kiss_port == control_port || Some(*kiss_port) == control_port.checked_add(1) {
                errors.push(err("kissPort", "Must differ from the control and data ports"));
            }
        }
        let xara = matches!(p.modem, ModemTarget::Xara { .. });
        if let ModemTarget::Data2g { control_port, kiss_port, spectrum, .. }
        | ModemTarget::VaraHf { control_port, kiss_port, spectrum, .. }
        | ModemTarget::Xara { control_port, kiss_port, spectrum, .. }
        | ModemTarget::Aether { control_port, kiss_port, spectrum, .. } = &mut p.modem
        {
            if let Some(why) =
                spectrum_error(spectrum, xara, [*control_port, control_port.saturating_add(1), *kiss_port])
            {
                errors.push(err("spectrum", why));
            }
        }
        if let ModemTarget::Data2g { host, .. }
        | ModemTarget::VaraHf { host, .. }
        | ModemTarget::Xara { host, .. }
        | ModemTarget::Aether { host, .. }
        | ModemTarget::Existing { host, .. } = &mut p.modem
        {
            *host = host.trim().to_string();
            if host.is_empty() || host.len() > HOST_MAX || host.contains(char::is_whitespace) {
                errors.push(err("host", "Enter a host name or address"));
            }
        }
        if let ModemTarget::Existing { control_port, data_port, broadcast_port, telemetry_url, .. } = &mut p.modem {
            for (field, port) in [("controlPort", Some(*control_port)), ("dataPort", Some(*data_port))]
                .into_iter()
                .chain([("broadcastPort", *broadcast_port)])
            {
                if port == Some(0) {
                    errors.push(err(field, "Port must be 1–65535"));
                }
            }
            if *data_port != 0 && data_port == control_port {
                errors.push(err("dataPort", "Must differ from the control port"));
            }
            if let Some(b) = *broadcast_port {
                if b != 0 && (b == *control_port || b == *data_port) {
                    errors.push(err("broadcastPort", "Must differ from the control and data ports"));
                }
            }
            *telemetry_url = telemetry_url.as_deref().map(str::trim).filter(|u| !u.is_empty()).map(String::from);
            if let Some(why) = telemetry_url.as_deref().and_then(telemetry_url_error) {
                errors.push(err("telemetryUrl", why));
            }
        }

        if let ModemTarget::BuiltIn { ports } = &p.modem {
            builtin_port_errors(ports, &mut errors);
        }

        for (field, value) in [
            ("qth", &mut p.qth),
            ("rig", &mut p.rig),
            ("power", &mut p.power),
            ("antenna", &mut p.antenna),
            ("email", &mut p.email),
            ("about", &mut p.about),
        ] {
            if let Some(why) = station_info(field, value) {
                errors.push(err(field, &why));
            }
        }

        if errors.is_empty() {
            Ok(p)
        } else {
            Err(errors)
        }
    }
}

/// The five ports must all be 1–65535 and differ (M5 §5.1); the data port is
/// `control + 1`, so the control port can't be 65535.
fn builtin_port_errors(ports: &BuiltInPorts, errors: &mut Vec<FieldError>) {
    if ports.control == 0 || ports.control == u16::MAX {
        errors.push(err("controlPort", "Port must be 1–65534 (the data port is the next one)"));
    }
    let all = ports.all();
    for (i, (field, port)) in all.iter().enumerate().skip(2) {
        if *port == 0 {
            errors.push(err(field, "Port must be 1–65535"));
        } else if all[..i].iter().any(|(_, q)| q == port) {
            errors.push(err(field, "Must differ from the other modem ports"));
        }
    }
}

pub fn to_row(p: &StationProfile) -> ProfileRow {
    let (kind, host, control_port, data_port, broadcast_port, telemetry_url) = match &p.modem {
        ModemTarget::Data2g { host, control_port, kiss_port, spectrum } => (
            "data2g",
            Some(host.clone()),
            Some(*control_port),
            control_port.checked_add(1),
            Some(*kiss_port),
            Some(spectrum.to_column()),
        ),
        ModemTarget::Xara { host, control_port, kiss_port, spectrum } => (
            "xara",
            Some(host.clone()),
            Some(*control_port),
            control_port.checked_add(1),
            Some(*kiss_port),
            Some(spectrum.to_column()),
        ),
        ModemTarget::Aether { host, control_port, kiss_port, spectrum } => (
            "aether",
            Some(host.clone()),
            Some(*control_port),
            control_port.checked_add(1),
            Some(*kiss_port),
            Some(spectrum.to_column()),
        ),
        ModemTarget::VaraHf { host, control_port, kiss_port, spectrum } => (
            "vara_hf",
            Some(host.clone()),
            Some(*control_port),
            control_port.checked_add(1),
            Some(*kiss_port),
            Some(spectrum.to_column()),
        ),
        ModemTarget::Existing { host, control_port, data_port, broadcast_port, telemetry_url } => (
            "existing",
            Some(host.clone()),
            Some(*control_port),
            Some(*data_port),
            *broadcast_port,
            telemetry_url.clone(),
        ),
        ModemTarget::Simulator => ("simulator", None, None, None, None, None),
        ModemTarget::BuiltIn { ports } => (
            "builtin",
            Some("127.0.0.1".to_string()),
            Some(ports.control),
            Some(ports.control.wrapping_add(1)),
            Some(ports.broadcast),
            None,
        ),
    };
    ProfileRow {
        id: p.id.clone(),
        callsign: p.callsign.clone(),
        name: p.name.clone(),
        grid: p.grid.clone(),
        modem_kind: kind.into(),
        host,
        control_port,
        data_port,
        broadcast_port,
        telemetry_url,
        lab: p.lab,
        receive_only: p.receive_only,
        qth: p.qth.clone(),
        rig: p.rig.clone(),
        power: p.power.clone(),
        antenna: p.antenna.clone(),
        email: p.email.clone(),
        about: p.about.clone(),
        ui_port: match &p.modem {
            ModemTarget::BuiltIn { ports } => Some(ports.ui),
            _ => None,
        },
        rigctld_port: match &p.modem {
            ModemTarget::BuiltIn { ports } => Some(ports.rigctld),
            _ => None,
        },
    }
}

pub fn from_row(r: &ProfileRow) -> Result<StationProfile, FieldError> {
    let modem = match r.modem_kind.as_str() {
        "existing" => ModemTarget::Existing {
            host: r.host.clone().unwrap_or_default(),
            control_port: r.control_port.unwrap_or(0),
            data_port: r.data_port.unwrap_or(0),
            broadcast_port: r.broadcast_port,
            telemetry_url: r.telemetry_url.clone(),
        },
        "xara" => ModemTarget::Xara {
            host: r.host.clone().unwrap_or_default(),
            control_port: r
                .control_port
                .filter(|port| (1..u16::MAX).contains(port))
                .ok_or_else(|| err("controlPort", "Invalid XARA port"))?,
            kiss_port: r.broadcast_port.unwrap_or(KISS_PORT),
            spectrum: SpectrumSource::from_column(r.telemetry_url.as_deref()).unwrap_or_else(SpectrumSource::xara),
        },
        "aether" => ModemTarget::Aether {
            host: r.host.clone().unwrap_or_default(),
            control_port: r
                .control_port
                .filter(|port| (1..u16::MAX).contains(port))
                .ok_or_else(|| err("controlPort", "Invalid Aether HF port"))?,
            kiss_port: r.broadcast_port.unwrap_or(KISS_PORT),
            spectrum: SpectrumSource::from_column(r.telemetry_url.as_deref()).unwrap_or_default(),
        },
        "vara_hf" => ModemTarget::VaraHf {
            host: r.host.clone().unwrap_or_default(),
            control_port: r
                .control_port
                .filter(|port| (1..u16::MAX).contains(port))
                .ok_or_else(|| err("controlPort", "Invalid VARA HF port"))?,
            kiss_port: r.broadcast_port.unwrap_or(KISS_PORT),
            spectrum: SpectrumSource::from_column(r.telemetry_url.as_deref()).unwrap_or_default(),
        },
        "data2g" => ModemTarget::Data2g {
            host: r.host.clone().unwrap_or_default(),
            control_port: r
                .control_port
                .filter(|port| (1..u16::MAX).contains(port))
                .ok_or_else(|| err("controlPort", "Invalid Data2G port"))?,
            kiss_port: r.broadcast_port.unwrap_or(KISS_PORT),
            spectrum: SpectrumSource::from_column(r.telemetry_url.as_deref()).unwrap_or_default(),
        },
        "simulator" => ModemTarget::Simulator,
        "builtin" => {
            let d = BuiltInPorts::default();
            ModemTarget::BuiltIn {
                ports: BuiltInPorts {
                    control: r.control_port.unwrap_or(d.control),
                    broadcast: r.broadcast_port.unwrap_or(d.broadcast),
                    ui: r.ui_port.unwrap_or(d.ui),
                    rigctld: r.rigctld_port.unwrap_or(d.rigctld),
                },
            }
        }
        other => return Err(err("modemKind", &format!("Unknown modem kind {other:?}"))),
    };
    Ok(StationProfile {
        id: r.id.clone(),
        callsign: r.callsign.clone(),
        name: r.name.clone(),
        grid: r.grid.clone(),
        modem,
        lab: r.lab,
        receive_only: r.receive_only,
        qth: r.qth.clone(),
        rig: r.rig.clone(),
        power: r.power.clone(),
        antenna: r.antenna.clone(),
        email: r.email.clone(),
        about: r.about.clone(),
    })
}

impl ModemTarget {
    /// Paired external modems can evict their current client if probed.
    pub fn probe_would_disrupt(&self, host: &str, port: u16) -> bool {
        let (Self::Data2g { host: saved, control_port, .. }
        | Self::VaraHf { host: saved, control_port, .. }
        | Self::Xara { host: saved, control_port, .. }
        | Self::Aether { host: saved, control_port, .. }) = self
        else {
            return false;
        };
        let local = |h: &str| {
            h.eq_ignore_ascii_case("localhost") || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
        };
        (saved.eq_ignore_ascii_case(host) || (local(saved) && local(host)))
            && (port == *control_port || control_port.checked_add(1) == Some(port))
    }

    pub fn driver(&self) -> mercury_adapter::ModemDriver {
        use mercury_adapter::ModemDriver;
        match self {
            Self::Data2g { .. } => ModemDriver::Data2g,
            Self::VaraHf { .. } => ModemDriver::VaraHf,
            Self::Xara { .. } => ModemDriver::Xara,
            Self::Aether { .. } => ModemDriver::Aether,
            Self::Existing { .. } | Self::BuiltIn { .. } | Self::Simulator => ModemDriver::Mercury,
        }
    }

    /// Where the spectrum comes from; `None` with Mercury, which sends it
    /// with its telemetry.
    pub fn spectrum_source(&self) -> Option<&SpectrumSource> {
        match self {
            Self::Data2g { spectrum, .. }
            | Self::VaraHf { spectrum, .. }
            | Self::Xara { spectrum, .. }
            | Self::Aether { spectrum, .. } => Some(spectrum),
            Self::Existing { .. } | Self::BuiltIn { .. } | Self::Simulator => None,
        }
    }

    pub fn capabilities(&self) -> mercury_adapter::ModemCapabilities {
        let mut caps = self.driver().adapter().capabilities();
        if let Self::Existing { telemetry_url, .. } = self {
            caps.telemetry = telemetry_url.is_some();
        }
        if let Some(spectrum) = self.spectrum_source() {
            caps.telemetry = matches!(spectrum, SpectrumSource::Modem { .. });
            caps.spectrum = *spectrum != SpectrumSource::Off;
        } else {
            caps.spectrum = caps.telemetry;
        }
        if matches!(self, Self::Simulator) {
            (caps.telemetry, caps.spectrum) = (false, false);
        }
        caps
    }
}
