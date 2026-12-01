#![cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(dead_code))]

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use reqwest::dns::{Addrs, Name, Resolve, Resolving};

use crate::crl::ConnectionCrl;
use crate::crl::TcpRetransmitStat;
use crate::utils::sync::MutexRecoverExt;

static WATCHED: AtomicBool = AtomicBool::new(false);
#[cfg(target_os = "macos")]
const RETRANSMIT_UNIT: &str = "bytes";
#[cfg(not(target_os = "macos"))]
const RETRANSMIT_UNIT: &str = "segments";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SocketKey {
    fd: i32,
    local: SocketAddr,
    peer: SocketAddr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TcpStats {
    retransmits: u64,
    mss: u32,
}

/// Resolves names with the system resolver (`getaddrinfo`) and remembers every
/// address it returned while the watch is active, so only sockets to those peers
/// are attributed to the client. Once the watch finishes, later lookups on a
/// cached client skip recording.
#[derive(Clone)]
pub(crate) struct PeerRecorder {
    recording: Arc<AtomicBool>,
    peers: Arc<Mutex<HashSet<IpAddr>>>,
}

impl Default for PeerRecorder {
    fn default() -> Self {
        Self {
            recording: Arc::new(AtomicBool::new(true)),
            peers: Arc::new(Mutex::new(HashSet::new())),
        }
    }
}

impl Resolve for PeerRecorder {
    fn resolve(&self, name: Name) -> Resolving {
        let recording = self.recording.clone();
        let peers = self.peers.clone();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            if recording.load(Ordering::Relaxed) {
                peers
                    .lock_recover()
                    .extend(addrs.iter().map(|addr| addr.ip().to_canonical()));
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

impl PeerRecorder {
    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> HashSet<IpAddr> {
        self.peers.lock_recover().clone()
    }

    fn finish(&self) -> HashSet<IpAddr> {
        self.recording.store(false, Ordering::Relaxed);
        std::mem::take(&mut *self.peers.lock_recover())
    }
}

pub(crate) struct Watch {
    prefer_post_quantum: bool,
    before: HashSet<SocketKey>,
    peers: Arc<PeerRecorder>,
    post_quantum_retry: Arc<AtomicBool>,
    crl: ConnectionCrl,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.peers.recording.store(false, Ordering::Relaxed);
    }
}

/// Starts watching the TCP connections a Snowflake login opens, and whether its
/// handshake needed a post-quantum HelloRetryRequest. Only the first login in a
/// process is watched; later logins, and platforms without per-connection TCP
/// counters, get `None` and the login client keeps reqwest's default resolver.
pub(crate) async fn watch(prefer_post_quantum: bool, crl: &ConnectionCrl) -> Option<Watch> {
    if cfg!(not(any(target_os = "linux", target_os = "macos"))) {
        return None;
    }
    if WATCHED.swap(true, Ordering::Relaxed) {
        return None;
    }
    Watch::start(prefer_post_quantum, crl).await
}

impl Watch {
    async fn start(prefer_post_quantum: bool, crl: &ConnectionCrl) -> Option<Watch> {
        let before =
            tokio::task::spawn_blocking(|| tcp_sockets().into_iter().map(|(key, _)| key).collect())
                .await
                .ok()?;
        Some(Watch {
            prefer_post_quantum,
            before,
            peers: Arc::default(),
            post_quantum_retry: Arc::default(),
            crl: crl.clone(),
        })
    }

    pub(crate) fn resolver(&self) -> Arc<PeerRecorder> {
        self.peers.clone()
    }

    pub(crate) fn post_quantum_retry(&self) -> Arc<AtomicBool> {
        self.post_quantum_retry.clone()
    }

    pub(crate) async fn finish(self) {
        let _ = tokio::task::spawn_blocking(move || self.report()).await;
    }

    fn report(self) {
        let retried = self.post_quantum_retry.load(Ordering::Relaxed);
        let warned = self.report_tcp(retried);
        if retried {
            if !warned {
                tracing::info!(
                    "The server requested a post-quantum TLS key share via HelloRetryRequest, \
                     adding one handshake round-trip; tls_prefer_post_quantum=true avoids the \
                     retry."
                );
            }
            self.crl.stats().record_post_quantum_hello_retry();
        }
    }

    fn report_tcp(&self, retried: bool) -> bool {
        let peers = self.peers.finish();
        if peers.is_empty() {
            return false;
        }
        let opened = opened_sockets(&self.before, &peers);
        let Some(stat) = summarize(&opened, self.prefer_post_quantum, retried) else {
            return false;
        };
        tracing::warn!("{}", warning(&stat));
        self.crl.stats().record_tcp(stat);
        true
    }
}

fn warning(stat: &TcpRetransmitStat) -> String {
    let hint = if stat.prefer_post_quantum {
        " Post-quantum TLS handshakes send larger packets; if this path drops large \
         packets, tls_prefer_post_quantum=false avoids sending them first."
    } else if stat.post_quantum_hello_retry {
        " The server requested a post-quantum key share, so the larger post-quantum \
         handshake was sent after a retry; tls_prefer_post_quantum=false cannot avoid it."
    } else {
        ""
    };
    format!(
        "{} of {} new TCP connections opened for login retransmitted data ({} {}). The \
         network path may be losing packets.{hint}",
        stat.lossy_connections, stat.connections, stat.retransmits, stat.retransmit_unit,
    )
}

fn opened_sockets(before: &HashSet<SocketKey>, peers: &HashSet<IpAddr>) -> Vec<TcpStats> {
    tcp_sockets()
        .into_iter()
        .filter(|(key, _)| peers.contains(&key.peer.ip().to_canonical()) && !before.contains(key))
        .map(|(_, stats)| stats)
        .collect()
}

fn summarize(
    opened: &[TcpStats],
    prefer_post_quantum: bool,
    post_quantum_hello_retry: bool,
) -> Option<TcpRetransmitStat> {
    let lossy_connections = opened.iter().filter(|s| s.retransmits > 0).count();
    (lossy_connections > 0).then(|| TcpRetransmitStat {
        connections: opened.len(),
        lossy_connections,
        retransmits: opened.iter().map(|s| s.retransmits).sum(),
        retransmit_unit: RETRANSMIT_UNIT,
        min_mss: opened.iter().map(|s| s.mss).min().unwrap_or_default(),
        prefer_post_quantum,
        post_quantum_hello_retry,
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn tcp_sockets() -> Vec<(SocketKey, TcpStats)> {
    open_fds()
        .into_iter()
        .filter_map(|fd| {
            let stats = tcp_stats(fd)?;
            let key = SocketKey {
                fd,
                local: inet_address(fd, libc::getsockname)?,
                peer: inet_address(fd, libc::getpeername)?,
            };
            Some((key, stats))
        })
        .collect()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn tcp_sockets() -> Vec<(SocketKey, TcpStats)> {
    Vec::new()
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn inet_address(
    fd: i32,
    query: unsafe extern "C" fn(
        libc::c_int,
        *mut libc::sockaddr,
        *mut libc::socklen_t,
    ) -> libc::c_int,
) -> Option<SocketAddr> {
    let mut storage = std::mem::MaybeUninit::<libc::sockaddr_storage>::zeroed();
    let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
    // SAFETY: `storage` is a writable buffer of `len` bytes; a closed or non-socket `fd` only makes the call fail.
    if unsafe { query(fd, storage.as_mut_ptr().cast(), &mut len) } != 0 {
        return None;
    }
    // SAFETY: `sockaddr_storage` is plain integers, so the zeroed buffer is valid wherever the kernel wrote less.
    let storage = unsafe { storage.assume_init() };
    let family = libc::c_int::from(storage.ss_family);
    let storage = std::ptr::from_ref(&storage);
    match family {
        libc::AF_INET => {
            // SAFETY: `sockaddr_storage` is large and aligned enough for `sockaddr_in`, and every byte of it is initialized.
            let addr = unsafe { &*storage.cast::<libc::sockaddr_in>() };
            Some(SocketAddr::from((
                addr.sin_addr.s_addr.to_ne_bytes(),
                u16::from_be(addr.sin_port),
            )))
        }
        libc::AF_INET6 => {
            // SAFETY: `sockaddr_storage` is large and aligned enough for `sockaddr_in6`, and every byte of it is initialized.
            let addr = unsafe { &*storage.cast::<libc::sockaddr_in6>() };
            Some(SocketAddr::from((
                addr.sin6_addr.s6_addr,
                u16::from_be(addr.sin6_port),
            )))
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn open_fds() -> Vec<i32> {
    std::fs::read_dir("/proc/self/fd")
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn open_fds() -> Vec<i32> {
    let pid = std::process::id() as libc::c_int;
    let entry_size = std::mem::size_of::<libc::proc_fdinfo>();
    // SAFETY: a null buffer of size 0 asks only for the required size.
    let needed =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new();
    }
    let capacity = needed as usize / entry_size + 16;
    let mut entries = Vec::<libc::proc_fdinfo>::with_capacity(capacity);
    // SAFETY: `entries` has room for `capacity` entries and that byte size is passed alongside.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            entries.as_mut_ptr().cast(),
            (capacity * entry_size) as libc::c_int,
        )
    };
    if written <= 0 {
        return Vec::new();
    }
    // SAFETY: the kernel initialized `written` bytes of whole `proc_fdinfo` entries, within the capacity.
    unsafe { entries.set_len((written as usize / entry_size).min(capacity)) };
    entries
        .into_iter()
        .filter(|entry| entry.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
        .map(|entry| entry.proc_fd)
        .collect()
}

#[cfg(target_os = "linux")]
fn tcp_stats(fd: i32) -> Option<TcpStats> {
    let mut info = std::mem::MaybeUninit::<libc::tcp_info>::zeroed();
    let mut len = std::mem::size_of::<libc::tcp_info>() as libc::socklen_t;
    // SAFETY: `info` is a writable buffer of `len` bytes; a closed or non-TCP `fd` only makes the call fail.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_INFO,
            info.as_mut_ptr().cast(),
            &mut len,
        )
    };
    // SAFETY: `tcp_info` is plain integers, so the zeroed buffer is valid even where the kernel wrote fewer bytes.
    let info = (rc == 0).then(|| unsafe { info.assume_init() })?;
    Some(TcpStats {
        retransmits: info.tcpi_total_retrans.into(),
        mss: info.tcpi_snd_mss,
    })
}

#[cfg(target_os = "macos")]
fn tcp_stats(fd: i32) -> Option<TcpStats> {
    let mut info = std::mem::MaybeUninit::<libc::tcp_connection_info>::zeroed();
    let mut len = std::mem::size_of::<libc::tcp_connection_info>() as libc::socklen_t;
    // SAFETY: `info` is a writable buffer of `len` bytes; a closed or non-TCP `fd` only makes the call fail.
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::IPPROTO_TCP,
            libc::TCP_CONNECTION_INFO,
            info.as_mut_ptr().cast(),
            &mut len,
        )
    };
    // SAFETY: `tcp_connection_info` is plain integers, so the zeroed buffer is valid even where the kernel wrote fewer bytes.
    let info = (rc == 0).then(|| unsafe { info.assume_init() })?;
    Some(TcpStats {
        retransmits: info.tcpi_txretransmitbytes,
        mss: info.tcpi_maxseg,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stats(retransmits: u64, mss: u32) -> TcpStats {
        TcpStats { retransmits, mss }
    }

    #[test]
    fn should_sum_retransmits_over_the_new_connections() {
        assert_eq!(
            summarize(
                &[stats(0, 1448), stats(3, 1380), stats(1, 1448)],
                false,
                true
            ),
            Some(TcpRetransmitStat {
                connections: 3,
                lossy_connections: 2,
                retransmits: 4,
                retransmit_unit: RETRANSMIT_UNIT,
                min_mss: 1380,
                prefer_post_quantum: false,
                post_quantum_hello_retry: true,
            })
        );
    }

    #[test]
    fn should_hint_at_post_quantum_only_when_it_was_sent() {
        let lossy = [stats(2, 1448), stats(0, 1448)];
        let plain = warning(&summarize(&lossy, false, false).expect("lossy"));
        assert!(
            plain.starts_with("1 of 2 new TCP connections opened for login retransmitted data"),
            "{plain}"
        );
        assert!(!plain.contains("tls_prefer_post_quantum"), "{plain}");
        assert!(
            warning(&summarize(&lossy, true, false).expect("lossy"))
                .ends_with("tls_prefer_post_quantum=false avoids sending them first."),
        );
        assert!(
            warning(&summarize(&lossy, false, true).expect("lossy"))
                .ends_with("tls_prefer_post_quantum=false cannot avoid it."),
        );
    }

    #[test]
    fn should_not_report_connections_without_retransmits() {
        assert_eq!(
            summarize(&[stats(0, 1448), stats(0, 1380)], false, false),
            None
        );
        assert_eq!(summarize(&[], false, false), None);
    }

    #[tokio::test]
    async fn should_record_resolved_addresses() {
        let recorder = PeerRecorder::default();
        let resolved: Vec<IpAddr> = recorder
            .resolve("localhost".parse().expect("name"))
            .await
            .expect("resolve")
            .map(|addr| addr.ip().to_canonical())
            .collect();
        assert!(!resolved.is_empty());
        assert_eq!(recorder.snapshot(), resolved.iter().copied().collect());
        assert_eq!(recorder.finish(), resolved.into_iter().collect());
        assert!(recorder.snapshot().is_empty());

        let after: Vec<IpAddr> = recorder
            .resolve("localhost".parse().expect("name"))
            .await
            .expect("resolve after finish")
            .map(|addr| addr.ip().to_canonical())
            .collect();
        assert!(!after.is_empty());
        assert!(recorder.snapshot().is_empty());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn should_count_only_new_connections_to_recorded_peers() {
        let before: HashSet<SocketKey> = tcp_sockets().into_iter().map(|(key, _)| key).collect();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let client =
            std::net::TcpStream::connect(listener.local_addr().expect("addr")).expect("connect");
        let (_server, _) = listener.accept().expect("accept");

        assert!(opened_sockets(&before, &HashSet::new()).is_empty());
        let opened = opened_sockets(&before, &HashSet::from([IpAddr::from([127, 0, 0, 1])]));
        assert!(opened.len() >= 2, "client and accepted sockets: {opened:?}");
        assert!(opened.iter().all(|s| s.mss > 0), "{opened:?}");
        drop(client);
    }

    #[tracing_test::traced_test]
    #[test]
    fn should_log_info_and_record_post_quantum_hello_retry_only_when_retried() {
        for retried in [false, true] {
            let crl = crate::crl::CrlManager::new().connection_crl();
            let watch = Watch {
                prefer_post_quantum: false,
                before: HashSet::new(),
                peers: Arc::default(),
                post_quantum_retry: Arc::new(AtomicBool::new(retried)),
                crl: crl.clone(),
            };
            watch.report();
            assert_eq!(
                matches!(
                    crl.pending_stats().as_slice(),
                    [crate::crl::Parked::PostQuantumHelloRetry { .. }]
                ),
                retried
            );
            assert_eq!(logs_contain("via HelloRetryRequest"), retried);
        }
    }
}
