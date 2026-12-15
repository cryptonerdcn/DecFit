//! Verify the server end of this exact connected TCP four-tuple. A live PID
//! alone is insufficient: it can release its listener while doing cleanup.
use anyhow::{Context, Result, ensure};
use std::net::{SocketAddr, SocketAddrV4};

pub(crate) fn owns(pid: u32, client: SocketAddr, server: SocketAddr) -> Result<bool> {
    let (SocketAddr::V4(client), SocketAddr::V4(server)) = (client, server) else {
        anyhow::bail!("managed connection must be IPv4 loopback")
    };
    ensure!(
        client.ip().is_loopback() && server.ip().is_loopback(),
        "managed connection is not local"
    );
    platform(pid, client, server)
}

#[cfg(target_os = "macos")]
fn platform(pid: u32, client: SocketAddrV4, server: SocketAddrV4) -> Result<bool> {
    let mut command = std::process::Command::new("/usr/sbin/lsof");
    crate::process_env::apply(&mut command);
    let output = command
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            "-iTCP",
            "-sTCP:ESTABLISHED",
            "-Fpn",
        ])
        .output()
        .context("cannot inspect native connected socket owner")?;
    ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "native socket owner query failed"
    );
    let text = std::str::from_utf8(&output.stdout)?;
    Ok(text.lines().any(|line| line == format!("p{pid}"))
        && text
            .lines()
            .any(|line| line == format!("n{server}->{client}")))
}

#[cfg(target_os = "linux")]
fn platform(pid: u32, client: SocketAddrV4, server: SocketAddrV4) -> Result<bool> {
    use std::{collections::BTreeSet, fs};
    let address = |value: SocketAddrV4| {
        format!(
            "{:08X}:{:04X}",
            u32::from_le_bytes(value.ip().octets()),
            value.port()
        )
    };
    let local = address(server);
    let remote = address(client);
    let table = fs::read_to_string(format!("/proc/{pid}/net/tcp"))?;
    let inodes: BTreeSet<_> = table
        .lines()
        .filter_map(|line| {
            let row: Vec<_> = line.split_whitespace().collect();
            (row.len() > 9 && row[1] == local && row[2] == remote && row[3] == "01")
                .then(|| format!("socket:[{}]", row[9]))
        })
        .collect();
    if inodes.is_empty() {
        return Ok(false);
    }
    for entry in fs::read_dir(format!("/proc/{pid}/fd"))? {
        if let Ok(target) = fs::read_link(entry?.path())
            && inodes.contains(target.to_string_lossy().as_ref())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(windows)]
fn platform(pid: u32, client: SocketAddrV4, server: SocketAddrV4) -> Result<bool> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_ALL,
    };
    let mut bytes = 0u32;
    let status = unsafe {
        GetExtendedTcpTable(
            std::ptr::null_mut(),
            &mut bytes,
            0,
            2,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    ensure!(
        status == 0 || status == 122,
        "native TCP owner table size query failed"
    );
    ensure!(
        (4..=8 * 1024 * 1024).contains(&bytes),
        "native TCP owner table size is invalid"
    );
    let mut storage = vec![0u64; (bytes as usize).div_ceil(8)];
    let status = unsafe {
        GetExtendedTcpTable(
            storage.as_mut_ptr().cast(),
            &mut bytes,
            0,
            2,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if status == 122 {
        return Ok(false);
    }
    ensure!(status == 0, "native TCP owner table query failed");
    let table = storage.as_ptr().cast::<MIB_TCPTABLE_OWNER_PID>();
    let count = unsafe { (*table).dwNumEntries as usize };
    let offset = std::mem::offset_of!(MIB_TCPTABLE_OWNER_PID, table);
    ensure!(
        count
            <= (bytes as usize).saturating_sub(offset)
                / std::mem::size_of::<MIB_TCPROW_OWNER_PID>(),
        "native TCP owner table row count is invalid"
    );
    // The aligned kernel buffer was size-checked before creating this slice.
    let rows = unsafe {
        std::slice::from_raw_parts(
            std::ptr::addr_of!((*table).table).cast::<MIB_TCPROW_OWNER_PID>(),
            count,
        )
    };
    Ok(rows.iter().any(|row| {
        row.dwOwningPid == pid
            && row.dwState == 5
            && row.dwLocalAddr == u32::from_ne_bytes(server.ip().octets())
            && row.dwRemoteAddr == u32::from_ne_bytes(client.ip().octets())
            && u16::from_be(row.dwLocalPort as u16) == server.port()
            && u16::from_be(row.dwRemotePort as u16) == client.port()
    }))
}
