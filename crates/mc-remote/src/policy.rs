//! What a paired device may do. Every command of the app is in one of four
//! groups below, and a new command that is in none does not compile: nothing
//! becomes remote by accident.

use mc_core::app::{AppCommand, AppSnapshot, GpsSource, GpsView, LogPlace, RigChange, RigConfig, WaitKind};
use serde::{Deserialize, Serialize};

/// The level the operator gave a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    /// Reads the chats, the lists, the radio and the spectrum.
    View,
    /// That, and uses the station on the air.
    Operate,
    /// That, and changes the station's settings.
    Settings,
}

/// What a command needs. `Station`: only at the station itself, whatever the
/// device's level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Need {
    Role(Role),
    Station,
}

macro_rules! commands {
    ($($need:expr => [$($name:ident),* $(,)?])*) => {
        /// What `cmd` needs.
        pub fn need(cmd: &AppCommand) -> Need {
            match cmd {
                $($(AppCommand::$name { .. } => $need,)*)*
            }
        }

        /// A command's name in Rust and on the wire's JSON.
        fn rust_name(cmd: &AppCommand) -> &'static str {
            match cmd {
                $($(AppCommand::$name { .. } => stringify!($name),)*)*
            }
        }

        const ALL: &[(&str, Need)] = &[$($((stringify!($name), $need),)*)*];
    };
}

const VIEW: Need = Need::Role(Role::View);
const OPERATE: Need = Need::Role(Role::Operate);
const SETTINGS: Need = Need::Role(Role::Settings);

commands! {
    // Reads what the station has; changes nothing and sends nothing.
    VIEW => [
        Snapshot, Conversations, History, SearchHistory, Heard, HeardBroadcasts, HeardObservations,
        MapStations, Activity, BeaconContent, PreviewBeaconFields, Qsos, Macros, Frequencies, BandLevels,
        RelayItems, RelaySettings, Plans, Nets, AwaySettings, ShareSettings, Transfers, FileSettings, RigSettings,
        AudioSettings, BuiltInInfo, GetWizard,
    ]
    // Uses the station: calls, chat, broadcasts, the radio.
    OPERATE => [
        SetReceiveOnly, Call, SetAutoConnect, CancelCall, Disconnect, Abort, Ping,
        SendChat, RetryChat, SaveDraft, Typing, React, SendViaRelay, CancelRelay, DecideRelay,
        SendCq, SetBeacon, SetBeaconInterval, SendBeaconNow, SetBeaconContent, SetBeaconFields,
        SendBroadcastMessage, SendNow, CancelWait, SetIgnoreBusy, SendUnencrypted,
        SetFavourite, UpdateQso, FinaliseQso, SendQsos, SaveMacro, DeleteMacro, ExpandMacro,
        // Asks PSK Reporter over the internet, in the station's name.
        PskSpots,
        RigSet, SetBandSpan, DismissRigBanner, Tune, SetTuneLevel, TuneToEntry,
        SaveFrequency, DeleteFrequency, RestoreSuggested,
        SetAway, SetAwaySettings, RequestInfo, SendEmail,
        ProposeQsy, AnswerQsy, QsyTuned, SuggestQsy, TuneSuggested,
        ProposePlan, AnswerPlan, CancelPlan, FinishPlan, SetPlanRadio, KeepPlan, DismissPlan, NetDo,
        DiscardPrepared, SendFile, AcceptFile, DeclineFile, ExtendFile, CancelFile,
    ]
    // Changes how the station is set up.
    SETTINGS => [
        ValidateProfile, SaveProfile, SelectProfile, SwitchModem, CheckBuiltInPorts, CheckEndpoints,
        SetRigConfig, TestRig, SerialPorts, HamlibModels, CatRadios, ImportCatFile, CatLog, SetBandLevels,
        SetAudio, SetBusyDetect, SetBusySettings, StartBusyCalibration, ClearBusyCalibration,
        SetRegion, SetSchedule, SetRelaySettings, SetShareSettings, SetFileSettings,
        SetFinaliseOnDisconnect, SetAdifMode, SaveLogProgram, SetLogTarget, DeleteLogTarget, TestLogTarget,
        SetGps, SetGpsOn, SetPskReporter, SetPskLookup,
        AcknowledgeEncryptionNotice, SetEncryptionOn, SetSigningOn, SetWizard,
    ]
    Need::Station => [
        // Names a program that the station starts.
        GetModemLaunch, SetModemLaunch,
        // Names a file on the station. A device sends or fetches the contents
        // instead (wire::Up::Upload and Open).
        PrepareFile, ExportLogbook, SaveLogFile, ExportConversation, ExportNet, ExportPublicKey, ReadPublicKey,
        AddTrustedStation, SaveDiagnostics,
        // The station's private key and whom it trusts. Deleting a station
        // deletes its key.
        CreateStationKey, DeleteStationKey, RemoveTrustedStation, DeleteProfile,
        // This computer: its file manager, its window's language and notices,
        // its updates and its end.
        ShowInFolder, DiagnosticsPreview, SetUiLanguage, SetNotifyPrefs, UpdateBlocker, HoldForUpdate, Shutdown,
    ]
}

/// `SendCq` to `sendCq`, as the command's JSON has it.
fn wire_name(rust: &str) -> String {
    let mut c = rust.chars();
    c.next().map(|f| f.to_ascii_lowercase()).into_iter().chain(c).collect()
}

/// `SendBeaconNow` to `send beacon now`, for the activity log.
pub fn words(cmd: &AppCommand) -> String {
    let mut out = String::new();
    for c in rust_name(cmd).chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push(' ');
        }
        out.push(c.to_ascii_lowercase());
    }
    match cmd {
        AppCommand::Call { peer }
        | AppCommand::Ping { peer }
        | AppCommand::SendChat { peer, .. }
        | AppCommand::SetAutoConnect { peer, .. } => {
            // As typed on the device: shown as text, on one line, and short.
            let peer: String = peer.chars().filter(|c| !c.is_control()).take(16).collect();
            format!("{out} ({peer})")
        }
        AppCommand::Tune { on } | AppCommand::SetBeacon { on } | AppCommand::SetReceiveOnly { on } => {
            format!("{out} ({})", if *on { "on" } else { "off" })
        }
        _ => out,
    }
}

/// The names of the commands a device with `role` may use.
pub fn allowed(role: Role) -> Vec<String> {
    ALL.iter().filter(|(_, n)| matches!(n, Need::Role(r) if *r <= role)).map(|(name, _)| wire_name(name)).collect()
}

pub fn may(role: Role, cmd: &AppCommand) -> Result<(), &'static str> {
    match need(cmd) {
        Need::Station => Err("remote.stationOnly"),
        Need::Role(r) if r > role => Err("remote.notAllowed"),
        Need::Role(_) => Ok(()),
    }
}

/// Only stops or refuses something: done however late it arrives.
pub fn stops(cmd: &AppCommand) -> bool {
    matches!(
        cmd,
        AppCommand::Tune { on: false }
            | AppCommand::Abort
            | AppCommand::Disconnect
            | AppCommand::CancelCall
            | AppCommand::CancelWait
            | AppCommand::CancelFile { .. }
            | AppCommand::DeclineFile { .. }
            | AppCommand::CancelRelay { .. }
            | AppCommand::DecideRelay { pass: false, .. }
            | AppCommand::CancelPlan { .. }
            | AppCommand::AnswerPlan { accept: false, .. }
            | AppCommand::SetBeacon { on: false }
            | AppCommand::SetAutoConnect { on: false, .. }
            | AppCommand::SetIgnoreBusy { on: false }
            | AppCommand::SetReceiveOnly { on: true }
    )
}

pub fn reads_only(cmd: &AppCommand) -> bool {
    need(cmd) == VIEW
}

/// Done by the operator at the station itself, `cmd` shows that they have taken
/// over. What the station's window sends without anyone there does not: auto-away,
/// and what its settings pages read.
pub fn takes_over(cmd: &AppCommand) -> bool {
    need(cmd) == OPERATE && !matches!(cmd, AppCommand::SetAway { auto: true, .. } | AppCommand::PskSpots { .. })
}

/// Worth a line in the activity log: what a device made the station do, not
/// what it only looked at or was still typing.
pub fn logged(cmd: &AppCommand) -> bool {
    !reads_only(cmd)
        && !matches!(
            cmd,
            AppCommand::Typing { .. }
                | AppCommand::SaveDraft { .. }
                | AppCommand::SetTuneLevel { .. }
                | AppCommand::SetBandSpan { .. }
                | AppCommand::ExpandMacro { .. }
                | AppCommand::ValidateProfile { .. }
                | AppCommand::DismissRigBanner { .. }
        )
}

pub fn starts_tune(cmd: &AppCommand) -> bool {
    matches!(cmd, AppCommand::Tune { on: true } | AppCommand::RigSet { change: RigChange::Tune })
}

/// What the command is called while it waits for a clear channel, if it can.
pub fn may_wait_as(cmd: &AppCommand) -> Option<WaitKind> {
    Some(match cmd {
        AppCommand::Call { .. } | AppCommand::Ping { .. } => WaitKind::Call,
        AppCommand::SendCq => WaitKind::Cq,
        AppCommand::SendBeaconNow => WaitKind::Beacon,
        AppCommand::SendBroadcastMessage { .. } => WaitKind::Message,
        AppCommand::NetDo { action } if action.sends() => WaitKind::Message,
        AppCommand::SuggestQsy { .. } => WaitKind::Qsy,
        cmd if starts_tune(cmd) => WaitKind::Tune,
        _ => return None,
    })
}

/// What a device may not point elsewhere: the folder of the program IonHamChat
/// starts for the radio, and what that program opens. A serial port may be one
/// the system lists, and a network radio a plain `host:port`: Hamlib also
/// takes files, and on some systems commands, in the same place.
pub fn rig_config_allowed(new: &RigConfig, now: &RigConfig, listed: &[String]) -> bool {
    let port = |new: &str, now: &str| new.is_empty() || new == now || listed.iter().any(|p| p == new);
    let (tcp, tcp_now) = (new.cat.tcp_addr.trim(), now.cat.tcp_addr.trim());
    let host_port = |s: &str| {
        s.rsplit_once(':').is_some_and(|(host, port)| {
            port.parse::<u16>().is_ok()
                && !host.is_empty()
                && host.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
        })
    };
    new.hamlib_dir == now.hamlib_dir
        && (tcp.is_empty() || tcp == tcp_now || host_port(tcp))
        && port(&new.cat.serial_port, &now.cat.serial_port)
        && port(&new.ptt.ptt_port, &now.ptt.ptt_port)
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or_default().to_string()
}

/// A screen that only looks does not get the operator's email address, and no
/// device gets more than the name of a file on the station.
pub fn redact(role: Role, snapshot: &mut AppSnapshot) {
    for t in &mut snapshot.log_targets {
        if let LogPlace::File { path } = &mut t.place {
            *path = file_name(path);
        }
    }
    if role == Role::View {
        snapshot.profiles.iter_mut().for_each(|p| p.email = None);
        hide_position(&mut snapshot.gps);
    }
}

/// The locator is what the station tells anyone; the exact place is not.
pub fn hide_position(gps: &mut GpsView) {
    (gps.lat, gps.lon) = (None, None);
}

/// The receiver a device may choose: one on a port that the station lists, or
/// the one it has.
pub fn gps_allowed(new: &GpsSource, now: &GpsSource, listed: &[String]) -> bool {
    match new {
        GpsSource::Serial { port, .. } => {
            listed.contains(port) || matches!(now, GpsSource::Serial { port: p, .. } if p == port)
        }
        GpsSource::Gpsd { .. } | GpsSource::Network { .. } => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_picks_a_gps_only_on_a_port_the_station_lists() {
        let serial = |p: &str| GpsSource::Serial { port: p.into(), baud: 9600 };
        let (now, listed) = (serial("/dev/serial0"), ["/dev/ttyACM0".to_string()]);
        assert!(gps_allowed(&serial("/dev/ttyACM0"), &now, &listed));
        assert!(gps_allowed(&serial("/dev/serial0"), &now, &listed), "the one it has");
        assert!(!gps_allowed(&serial("/etc/passwd"), &now, &listed));
        assert!(!gps_allowed(&serial("/dev/ttyACM1"), &GpsSource::Gpsd { host: "::1".into(), port: 2947 }, &listed));
    }

    /// The names are the ones the window uses (the generated TypeScript type).
    #[test]
    fn every_command_of_the_app_is_listed_under_its_own_name() {
        let ts = include_str!("../../../apps/desktop/src/bindings/AppCommand.ts");
        let mut ours: Vec<String> = ALL.iter().map(|(n, _)| wire_name(n)).collect();
        for name in &ours {
            assert!(ts.contains(&format!("\"type\": \"{name}\"")), "{name} is not a command");
        }
        assert_eq!(ts.matches("\"type\": \"").count(), ours.len(), "a command is missing");
        ours.sort();
        let before = ours.len();
        ours.dedup();
        assert_eq!(ours.len(), before, "a command is in two groups");
    }

    #[test]
    fn a_level_has_everything_the_one_below_it_has() {
        let (v, o, s) = (allowed(Role::View), allowed(Role::Operate), allowed(Role::Settings));
        assert!(v.iter().all(|c| o.contains(c)) && o.iter().all(|c| s.contains(c)));
        assert!(!v.contains(&"sendCq".into()) && o.contains(&"sendCq".into()));
        assert!(!o.contains(&"setRigConfig".into()) && s.contains(&"setRigConfig".into()));
    }

    /// No command that takes a path or a program is remote. Read from the
    /// contract's own source, so that a new one is caught.
    #[test]
    fn no_remote_command_names_a_path() {
        let src = include_str!("../../mc-core/src/app/contract.rs");
        let body = src.split("pub enum AppCommand {").nth(1).unwrap().split("\n}\n").next().unwrap();
        let mut name = String::new();
        let mut found = Vec::new();
        for line in body.lines() {
            if line.starts_with("    ") && line[4..].starts_with(|c: char| c.is_ascii_uppercase()) {
                name = line.trim().trim_end_matches([',', '{', ' ']).to_string();
            }
            let field = line.trim();
            if ["path:", "launch:", "hamlib_dir:", "dir:"].iter().any(|f| field.starts_with(f)) {
                found.push(name.clone());
            }
        }
        assert!(found.len() >= 9, "{found:?}");
        for name in found {
            let need = ALL.iter().find(|(n, _)| *n == name).unwrap().1;
            // Listing Hamlib's radios is asked with the folder in use (server.rs).
            assert!(need == Need::Station || name == "HamlibModels", "{name} names a path");
        }
    }

    #[test]
    fn a_device_cannot_point_the_radio_at_another_program_or_file() {
        let now = RigConfig::default();
        let with = |f: fn(&mut RigConfig)| {
            let mut c = RigConfig::default();
            f(&mut c);
            rig_config_allowed(&c, &now, &["COM3".into()])
        };
        assert!(with(|c| c.cat.serial_port = "COM3".into()));
        assert!(with(|c| c.cat.baud = 9600));
        assert!(!with(|c| c.hamlib_dir = "\\\\evil\\share".into()));
        assert!(!with(|c| c.cat.serial_port = "|sh".into()));
        assert!(with(|c| c.cat.tcp_addr = "192.168.1.9:4992".into()));
        assert!(!with(|c| c.cat.tcp_addr = "|sh:1".into()) && !with(|c| c.cat.tcp_addr = "/etc/passwd".into()));
        assert!(!with(|c| c.ptt.ptt_port = "/etc/passwd".into()));
    }

    #[test]
    fn an_empty_shack_takes_nothing_over() {
        assert!(takes_over(&AppCommand::SetAway { on: false, auto: false }) && takes_over(&AppCommand::SendCq));
        for by_itself in [AppCommand::SetAway { on: true, auto: true }, AppCommand::CatLog, AppCommand::Snapshot] {
            assert!(!takes_over(&by_itself), "{by_itself:?}");
        }
    }

    #[test]
    fn a_device_may_send_contacts_but_not_name_a_file() {
        assert_eq!(need(&AppCommand::SaveLogFile { id: None, path: "/x.adi".into() }), Need::Station);
        assert_eq!(need(&AppCommand::SendQsos { id: None }), OPERATE);
        assert_eq!(file_name("/home/pat/logs/my.adi"), "my.adi");
        assert_eq!(file_name("C:\\Users\\pat\\my.adi"), "my.adi");
    }

    #[test]
    fn stopping_is_never_too_late() {
        assert!(stops(&AppCommand::Tune { on: false }) && !stops(&AppCommand::Tune { on: true }));
        assert!(stops(&AppCommand::SetReceiveOnly { on: true }) && !stops(&AppCommand::SetReceiveOnly { on: false }));
        assert_eq!(words(&AppCommand::Call { peer: "ZS6ABC\n".into() }), "call (ZS6ABC)");
    }
}
