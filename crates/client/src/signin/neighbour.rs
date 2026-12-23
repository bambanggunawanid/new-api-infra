//! Who is at the other end of a connection inside this computer. Linux tells it to everybody; elsewhere a browser's
//! address does not stand in a list that others can read, and nothing is asked.

#[cfg(target_os = "linux")]
use std::path::Path;

/// The list of connections of a busy machine is much smaller.
#[cfg(target_os = "linux")]
const LARGEST_LIST: u64 = 16 * 1024 * 1024;

/// Whether the connection that comes from `peer` belongs to another user of this computer. Without an answer it does not:
/// a browser outside of a container cannot be looked up, for example.
#[cfg(target_os = "linux")]
pub(super) async fn is_somebody_else(peer: u16, own: u16) -> bool {
    use std::os::unix::fs::MetadataExt;
    let look = move || {
        let me = std::fs::metadata("/proc/self").ok()?.uid();
        let list = crate::files::read_at_most(Path::new("/proc/net/tcp"), LARGEST_LIST).ok()??;
        Some(is_foreign(&String::from_utf8_lossy(&list), peer, own, me))
    };
    tokio::task::spawn_blocking(look).await.ok().flatten().unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
pub(super) async fn is_somebody_else(_peer: u16, _own: u16) -> bool {
    false
}

/// Reads `/proc/net/tcp`: number, own address, other address, state, queues, timer, retries, user, timeouts, inode.
#[cfg(target_os = "linux")]
fn is_foreign(list: &str, peer: u16, own: u16, me: u32) -> bool {
    let is_port = |address: Option<&str>, wanted: u16| {
        address
            .and_then(|a| a.rsplit_once(':'))
            .is_some_and(|(_, port)| u16::from_str_radix(port, 16).is_ok_and(|port| port == wanted))
    };
    list.lines().skip(1).any(|line| {
        let mut fields = line.split_whitespace().skip(1);
        let ours = is_port(fields.next(), peer) && is_port(fields.next(), own);
        let user = fields.nth(4).and_then(|user| user.parse::<u32>().ok());
        let inode = fields.nth(1);
        // The relay of a Windows browser runs as root, and root can do everything anyway. But a connection that its owner
        // has already closed is listed as root's as well, without an inode.
        let by_root = user == Some(0) && inode.is_some_and(|inode| inode != "0");
        ours && user.is_some_and(|user| user != me) && !by_root
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const HEAD: &str =
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";

    #[test]
    fn a_connection_of_another_user_is_recognised() {
        let line = |user: u32, inode: u32| {
            format!(
                "{HEAD}   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1001        0 77 1\n   \
                 1: 0100007F:9C40 0100007F:1F90 01 00000000:00000000 00:00000000 00000000 {user:5}        0 {inode} 1 0\n"
            )
        };
        let foreign = |user, inode| is_foreign(&line(user, inode), 40000, 8080, 1000);
        assert!(foreign(1001, 5));
        assert!(!foreign(1000, 5));
        assert!(!foreign(0, 5), "the relay of a Windows browser");
        assert!(foreign(0, 0), "closed by whoever it was");
        assert!(!is_foreign(&line(1001, 5), 40001, 8080, 1000), "not in the list");
        assert!(!is_foreign("nonsense\nx y", 40000, 8080, 1000));
    }

    #[tokio::test]
    async fn our_own_connection_is_ours() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let own = listener.local_addr().unwrap().port();
        let _stream = tokio::net::TcpStream::connect(("127.0.0.1", own)).await.unwrap();
        let (_, peer) = listener.accept().await.unwrap();
        assert!(!is_somebody_else(peer.port(), own).await);
    }
}
