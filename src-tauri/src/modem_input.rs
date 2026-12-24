//! Which sound input a modem is using, so that a spectrum needs no setting up
//! with VARA HF and Data2G. Nothing is asked of the modem, and none of its
//! files are read: the system says which program listens on the modem's
//! control port, and which sound inputs that program has open.
//!
//! Windows tells it for every program (WASAPI's audio sessions; the older
//! sound interfaces run on top of it). Linux tells it through PulseAudio or
//! PipeWire, for programs of the same user. Each answer is a sound input's id
//! as sound_input.rs knows it.

/// The one sound input the program listening on TCP `port` is using.
pub fn used_by(port: u16) -> Result<String, String> {
    let owners = system::listening_on(port)?;
    if owners.is_empty() {
        return Err(format!("no program was found behind port {port} of this computer"));
    }
    only(system::inputs_of(&owners)?)
}

fn only(mut inputs: Vec<String>) -> Result<String, String> {
    inputs.sort();
    inputs.dedup();
    match inputs.len() {
        0 => Err("the modem was not found to use a sound input".into()),
        1 => Ok(inputs.remove(0)),
        _ => Err("the modem uses more than one sound input".into()),
    }
}

#[cfg(windows)]
mod system {
    use windows::core::{Interface, Result};
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
    use windows::Win32::Media::Audio::{
        eCapture, AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
        IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    /// The system's table of listening TCP ports, as the bytes of its rows'
    /// count and the rows.
    fn listeners(family: u32) -> std::result::Result<Vec<u32>, String> {
        let mut size = 0u32;
        // The table can grow between asking its size and reading it.
        for _ in 0..5 {
            let mut table = vec![0u32; size.div_ceil(4) as usize];
            let at = (size > 0).then(|| table.as_mut_ptr().cast());
            // SAFETY: `at` is null or points at `size` writable bytes.
            let code = unsafe { GetExtendedTcpTable(at, &mut size, false, family, TCP_TABLE_OWNER_PID_LISTENER, 0) };
            if code == NO_ERROR.0 && !table.is_empty() {
                return Ok(table);
            }
            if code != NO_ERROR.0 && code != ERROR_INSUFFICIENT_BUFFER.0 {
                return Err(format!("Windows does not tell which program is the modem (error {code})"));
            }
        }
        Err("Windows does not tell which program is the modem".into())
    }

    /// The table's rows: a count, then that many of `T`.
    fn rows<T: Copy>(table: &[u32]) -> Vec<T> {
        const { assert!(align_of::<T>() == 4 && size_of::<T>().is_multiple_of(4)) };
        let Some((count, rest)) = table.split_first() else { return Vec::new() };
        let fit = std::mem::size_of_val(rest) / size_of::<T>();
        let n = (*count as usize).min(fit);
        // SAFETY: `n` rows fit in `rest`, which is aligned for them, and a row
        // is plain numbers.
        unsafe { std::slice::from_raw_parts(rest.as_ptr().cast::<T>(), n) }.to_vec()
    }

    pub fn listening_on(port: u16) -> std::result::Result<Vec<u32>, String> {
        // Ports are in network order in the low half.
        let ours = |p: u32| u16::from_be(p as u16) == port;
        let v4 = rows::<MIB_TCPROW_OWNER_PID>(&listeners(u32::from(AF_INET.0))?);
        // A computer without IPv6 has no such table.
        let v6 = listeners(u32::from(AF_INET6.0)).unwrap_or_default();
        let v6 = rows::<MIB_TCP6ROW_OWNER_PID>(&v6);
        let v4 = v4.iter().filter(|r| ours(r.dwLocalPort)).map(|r| r.dwOwningPid);
        Ok(v4.chain(v6.iter().filter(|r| ours(r.dwLocalPort)).map(|r| r.dwOwningPid)).collect())
    }

    struct Com;

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: pairs with the CoInitializeEx that made this.
            unsafe { CoUninitialize() }
        }
    }

    pub fn inputs_of(owners: &[u32]) -> std::result::Result<Vec<String>, String> {
        // A thread of its own: COM's mode belongs to the thread, and this one
        // may be shared with code that chose another.
        std::thread::scope(|s| {
            s.spawn(|| sessions(owners)).join().map_err(|_| "Windows' sound system did not answer".to_string())?
        })
    }

    fn sessions(owners: &[u32]) -> std::result::Result<Vec<String>, String> {
        let words = |e: windows::core::Error| format!("Windows' sound system: {e}");
        // SAFETY: a new thread; `Com` ends it after every interface is gone.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().map_err(words)?;
        let _com = Com;
        // SAFETY: plain COM calls on interfaces that this function holds.
        unsafe {
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(words)?;
            let devices = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE).map_err(words)?;
            let count = devices.GetCount().map_err(words)?;
            // An input that cannot be looked at is not the only one there is.
            Ok((0..count)
                .filter_map(|i| devices.Item(i).ok())
                .filter(|d| in_use(d, owners).unwrap_or(false))
                .filter_map(|d| id(&d).ok())
                .collect())
        }
    }

    /// Whether one of `owners` is recording from this input now.
    unsafe fn in_use(device: &IMMDevice, owners: &[u32]) -> Result<bool> {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()? {
            let Ok(session) = sessions.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
            let active = session.GetState().is_ok_and(|s| s == AudioSessionStateActive);
            if active && session.GetProcessId().is_ok_and(|pid| owners.contains(&pid)) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    unsafe fn id(device: &IMMDevice) -> Result<String> {
        let text = device.GetId()?;
        let id = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(id?)
    }
}

#[cfg(target_os = "linux")]
mod system {
    use pulseaudio::protocol::{self, Command, CommandReply, Prop, Props};
    use std::collections::HashSet;
    use std::ffi::CString;
    use std::fs;
    use std::io::BufReader;
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    /// The longest one answer of the sound server may take.
    const ANSWER_WITHIN: Duration = Duration::from_secs(1);

    /// The sockets listening on `port`, from the text of /proc/net/tcp.
    pub(super) fn sockets(table: &str, port: u16) -> Vec<u64> {
        let row = |line: &str| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (_, local) = f.get(1)?.rsplit_once(':')?;
            // 0A: listening.
            let ours = *f.get(3)? == "0A" && u16::from_str_radix(local, 16).ok()? == port;
            ours.then(|| f.get(9)?.parse().ok()).flatten()
        };
        table.lines().skip(1).filter_map(row).collect()
    }

    pub fn listening_on(port: u16) -> Result<Vec<u32>, String> {
        let table = |file| fs::read_to_string(file).unwrap_or_default();
        let mut inodes = sockets(&table("/proc/net/tcp"), port);
        inodes.extend(sockets(&table("/proc/net/tcp6"), port));
        if inodes.is_empty() {
            return Ok(Vec::new());
        }
        let names: HashSet<String> = inodes.iter().map(|i| format!("socket:[{i}]")).collect();
        let holds = |pid: &u32| {
            // Another user's program does not show its files.
            fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|d| {
                d.flatten().any(|f| fs::read_link(f.path()).is_ok_and(|l| names.contains(&*l.to_string_lossy())))
            })
        };
        Ok(processes().filter(holds).collect())
    }

    fn processes() -> impl Iterator<Item = u32> {
        fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok())
    }

    fn program(pid: u32) -> String {
        let link = fs::read_link(format!("/proc/{pid}/exe")).unwrap_or_default();
        link.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn user(pid: u32) -> Option<u32> {
        fs::metadata(format!("/proc/{pid}")).ok().map(|m| m.uid())
    }

    /// Under Wine (VARA HF on Linux) one server holds every program's sockets,
    /// and the programs play and record by themselves.
    fn with_wine_programs(owners: &[u32]) -> HashSet<u32> {
        let mut all: HashSet<u32> = owners.iter().copied().collect();
        for server in owners.iter().filter(|p| program(**p).starts_with("wineserver")) {
            let of = user(*server);
            all.extend(processes().filter(|p| user(*p) == of && program(*p).starts_with("wine")));
        }
        all
    }

    /// A number the client gave as text, which may end in a zero byte.
    fn pid(props: &Props) -> Option<u32> {
        let text = props.get(Prop::ApplicationProcessId)?;
        std::str::from_utf8(text).ok()?.trim_end_matches('\0').parse().ok()
    }

    /// One connection to the sound server, to ask it a few things. The client
    /// that cpal uses cannot list who is recording.
    struct Server {
        socket: BufReader<UnixStream>,
        version: u16,
        asked: u32,
    }

    impl Server {
        fn connect() -> Result<Server, String> {
            let none = || "no PulseAudio or PipeWire to ask which sound input the modem uses".to_string();
            let path = pulseaudio::socket_path_from_env().ok_or_else(none)?;
            let socket = UnixStream::connect(path).map_err(|_| none())?;
            let limit = Some(ANSWER_WITHIN);
            socket.set_read_timeout(limit).and(socket.set_write_timeout(limit)).map_err(|e| e.to_string())?;
            let version = protocol::MAX_VERSION;
            let mut server = Server { socket: BufReader::new(socket), version, asked: 0 };
            let cookie = pulseaudio::cookie_path_from_env().and_then(|p| fs::read(p).ok()).unwrap_or_default();
            let auth = protocol::AuthParams { version, supports_shm: false, supports_memfd: false, cookie };
            let reply: protocol::AuthReply = server.ask(Command::Auth(auth))?;
            server.version = version.min(reply.version);
            let mut props = Props::new();
            props.set(Prop::ApplicationName, CString::from(c"IonHamChat"));
            let _: protocol::SetClientNameReply = server.ask(Command::SetClientName(props))?;
            Ok(server)
        }

        fn ask<T: CommandReply>(&mut self, question: Command) -> Result<T, String> {
            let words = |e: protocol::ProtocolError| format!("the sound server: {e}");
            protocol::write_command_message(self.socket.get_mut(), self.asked, &question, self.version)
                .map_err(words)?;
            let (answered, reply) = protocol::read_reply_message(&mut self.socket, self.version).map_err(words)?;
            if answered != self.asked {
                return Err("the sound server answered another question".into());
            }
            self.asked += 1;
            Ok(reply)
        }
    }

    pub fn inputs_of(owners: &[u32]) -> Result<Vec<String>, String> {
        let owners = with_wine_programs(owners);
        let mut server = Server::connect()?;
        let recording: protocol::SourceOutputInfoList = server.ask(Command::GetSourceOutputInfoList)?;
        let clients: protocol::ClientInfoList = server.ask(Command::GetClientInfoList)?;
        let sources: protocol::SourceInfoList = server.ask(Command::GetSourceInfoList)?;
        let of_client = |i: u32| clients.iter().find(|c| c.index == i).and_then(|c| pid(&c.props));
        let ours = recording
            .iter()
            .filter(|r| pid(&r.props).or_else(|| of_client(r.client_index?)).is_some_and(|p| owners.contains(&p)));
        Ok(ours
            .filter_map(|r| sources.iter().find(|s| s.index == r.source_index))
            .map(|s| s.name.to_string_lossy().into_owned())
            .collect())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod system {
    const UNKNOWN: &str = "this system does not tell which sound input the modem uses";

    pub fn listening_on(_port: u16) -> Result<Vec<u32>, String> {
        Err(UNKNOWN.into())
    }

    pub fn inputs_of(_owners: &[u32]) -> Result<Vec<String>, String> {
        Err(UNKNOWN.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_input_is_an_answer() {
        assert_eq!(only(vec!["rx".into(), "rx".into()]).as_deref(), Ok("rx"));
        assert!(only(vec![]).unwrap_err().contains("not found"));
        assert!(only(vec!["mic".into(), "rx".into()]).unwrap_err().contains("more than one"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn listening_sockets_are_read_from_the_systems_table() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:206C 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0 100 0 0 10 0
   1: 0100007F:206C 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 4243 1 0 100 0 0 10 0
   2: 00000000:206D 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4244 1 0 100 0 0 10 0
   3: broken";
        assert_eq!(system::sockets(table, 8300), [4242]);
        assert_eq!(system::sockets("", 8300), [0u64; 0]);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn the_program_behind_a_port_is_found() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            // A computer without IPv6 cannot listen there.
            let Ok(listener) = std::net::TcpListener::bind(address) else { continue };
            let port = listener.local_addr().unwrap().port();
            assert!(system::listening_on(port).unwrap().contains(&std::process::id()), "{address}");
            drop(listener);
            assert!(!system::listening_on(port).unwrap().contains(&std::process::id()), "{address}");
        }
    }
}
