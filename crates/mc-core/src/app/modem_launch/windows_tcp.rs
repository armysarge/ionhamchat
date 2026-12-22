use std::io;
use std::mem::size_of;
use std::net::IpAddr;
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
};

// Both Windows tables start with the row count and use four-byte alignment.
trait ListenerRow: Copy {
    const FAMILY: u16;
}

impl ListenerRow for MIB_TCPROW_OWNER_PID {
    const FAMILY: u16 = windows_sys::Win32::Networking::WinSock::AF_INET;
}

impl ListenerRow for MIB_TCP6ROW_OWNER_PID {
    const FAMILY: u16 = windows_sys::Win32::Networking::WinSock::AF_INET6;
}

fn any_listener<Row: ListenerRow>(matches: impl Fn(Row) -> bool) -> io::Result<bool> {
    let mut table = vec![0u32; 128];
    loop {
        let mut bytes = (table.len() * size_of::<u32>()) as u32;
        // SAFETY: table is writable, aligned, and has the supplied byte capacity.
        let result = unsafe {
            GetExtendedTcpTable(
                table.as_mut_ptr().cast(),
                &mut bytes,
                0,
                Row::FAMILY.into(),
                TCP_TABLE_OWNER_PID_LISTENER,
                0,
            )
        };
        match result {
            ERROR_INSUFFICIENT_BUFFER => table.resize((bytes as usize).div_ceil(size_of::<u32>()), 0),
            NO_ERROR => break,
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    }
    let count = table[0] as usize;
    if count > ((table.len() - 1) * size_of::<u32>()) / size_of::<Row>() {
        return Err(io::Error::other("Invalid Windows TCP listener table"));
    }
    let rows = table[1..].as_ptr().cast::<Row>();
    // SAFETY: the row type is the integer-only struct for the requested
    // family, the buffer is aligned, and the row count was bounds-checked.
    Ok(unsafe { std::slice::from_raw_parts(rows, count) }.iter().copied().any(matches))
}

pub(super) fn in_use(addresses: &[IpAddr], port: u16) -> io::Result<bool> {
    if addresses.iter().any(IpAddr::is_ipv4)
        && any_listener::<MIB_TCPROW_OWNER_PID>(|row| {
            let ip = IpAddr::from(row.dwLocalAddr.to_ne_bytes());
            u16::from_be(row.dwLocalPort as u16) == port && (ip.is_unspecified() || addresses.contains(&ip))
        })?
    {
        return Ok(true);
    }
    addresses
        .iter()
        .any(IpAddr::is_ipv6)
        .then(|| {
            any_listener::<MIB_TCP6ROW_OWNER_PID>(|row| {
                let ip = IpAddr::from(row.ucLocalAddr);
                u16::from_be(row.dwLocalPort as u16) == port && (ip.is_unspecified() || addresses.contains(&ip))
            })
        })
        .transpose()
        .map(|found| found.unwrap_or(false))
}
