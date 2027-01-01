//! Tells the window which connections to the Mac the chats' commands have open. The Mac knows a
//! connection by this PC's port, so the window can ask it what each one does there.

use std::collections::{HashMap, HashSet};
use std::ptr;
use std::sync::Arc;
use std::time::Duration;

use feresa_protocol::{MacCommand, MacCommands};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, MIB_TCP_STATE_LISTEN, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID,
    TCP_TABLE_OWNER_PID_ALL,
};
use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};

use super::{LOOKS_AGAIN, follow};
use crate::Core;

/// While one has not connected yet.
const CONNECTS: Duration = Duration::from_millis(250);

pub(crate) async fn keep_telling(core: Arc<Core>) {
    let mut changes = follow::changes();
    let mut ports: HashMap<u32, u16> = HashMap::new();
    loop {
        changes.mark_unchanged();
        let open = core.programs.to_mac();
        ports.retain(|pid, _| open.iter().any(|(it, ..)| it == pid));
        if open.iter().any(|(pid, ..)| !ports.contains_key(pid)) {
            for (pid, port) in connected() {
                if open.iter().any(|(it, ..)| *it == pid) {
                    ports.insert(pid, port);
                }
            }
        }
        let commands: Vec<MacCommand> = open
            .iter()
            .filter_map(|(pid, thread_id, session_id, what)| {
                Some(MacCommand {
                    thread_id: thread_id.clone(),
                    session_id: session_id.clone(),
                    port: *ports.get(pid)?,
                    what: what.clone(),
                })
            })
            .collect();
        let again = match (open.len(), commands.len()) {
            (0, _) => Duration::MAX,
            (open, connected) if open > connected => CONNECTS,
            _ => LOOKS_AGAIN,
        };
        core.browser.tell_mac(MacCommands { commands });
        let _ = tokio::time::timeout(again, changes.changed()).await;
    }
}

/// This PC's end of every TCP connection with the process it belongs to.
fn connected() -> Vec<(u32, u16)> {
    // A port stands in the low half, in the network's order.
    let port = |port: u32| u16::from_be(port as u16);
    let (v4, v6) = tables();
    let v4 = v4.iter().filter(|it| it.dwRemotePort != 0);
    let v6 = v6.iter().filter(|it| it.dwRemotePort != 0);
    v4.map(|it| (it.dwOwningPid, port(it.dwLocalPort)))
        .chain(v6.map(|it| (it.dwOwningPid, port(it.dwLocalPort))))
        .collect()
}

/// The processes that wait for connections.
pub(super) fn listening() -> HashSet<u32> {
    let listens = |state: u32| state == MIB_TCP_STATE_LISTEN as u32;
    let (v4, v6) = tables();
    let v4 = v4.iter().filter(|it| listens(it.dwState));
    let v6 = v6.iter().filter(|it| listens(it.dwState));
    let v4 = v4.map(|it| it.dwOwningPid);
    v4.chain(v6.map(|it| it.dwOwningPid)).collect()
}

fn tables() -> (Vec<MIB_TCPROW_OWNER_PID>, Vec<MIB_TCP6ROW_OWNER_PID>) {
    (rows(AF_INET.into()), rows(AF_INET6.into()))
}

/// The table of one address family, whose rows are `Row`: their count, then the rows.
fn rows<Row: Copy>(family: u32) -> Vec<Row> {
    const HEAD: usize = size_of::<u32>();
    const { assert!(align_of::<Row>() == align_of::<u32>()) };
    let mut size = 0u32;
    loop {
        let mut table = vec![0u32; (size as usize).div_ceil(HEAD)];
        let into = match table.is_empty() {
            true => ptr::null_mut(),
            false => table.as_mut_ptr().cast(),
        };
        // SAFETY: `into` has room for `size` bytes, or is null with a size of 0.
        let said =
            unsafe { GetExtendedTcpTable(into, &mut size, 0, family, TCP_TABLE_OWNER_PID_ALL, 0) };
        match said {
            ERROR_INSUFFICIENT_BUFFER => continue,
            NO_ERROR if !table.is_empty() => {
                let room = (table.len() - 1) * HEAD / size_of::<Row>();
                let count = (table[0] as usize).min(room);
                // SAFETY: Windows wrote `count` rows behind the count, all inside `table`, and a row
                // is as aligned as the count is.
                return unsafe {
                    std::slice::from_raw_parts(table.as_ptr().add(1).cast::<Row>(), count).to_vec()
                };
            }
            _ => {
                tracing::warn!(said, "cannot read this PC's connections");
                return Vec::new();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{TcpListener, TcpStream};

    use super::*;

    #[test]
    fn a_connections_port_is_found_by_its_process() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let listener = TcpListener::bind(address).unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let ours = (std::process::id(), stream.local_addr().unwrap().port());
            assert!(connected().contains(&ours), "{address}");
            let idle = TcpListener::bind(address).unwrap();
            let listens = (ours.0, idle.local_addr().unwrap().port());
            assert!(!connected().contains(&listens), "{address} only listens");
            assert!(listening().contains(&ours.0), "{address} listens");
        }
    }
}
