//! One unconnected socket while the list is visible. Close it before handing
//! the warm association back to the normal dedicated room flow.
use super::*;
use core::{
    fmt::Write,
    net::{Ipv4Addr, SocketAddrV4 as Addr},
};
use halo_menu::lobby::browser::Browser;
use halo_net::directory::{self as wire, MAX_PACKET};

const SWITCH: &str = "discovery.txt";
const MASTER: &str = "master.txt";
const MASTER_CACHE: &str = "master_cache.txt";
const FAVORITES: &str = "favorites.txt";
const SO_BROADCAST: i32 = 0x20;

static mut MASTER_HOST: [u8; 254] = [0; 254];
static mut MASTER_HOST_LEN: usize = 0;
static mut MASTER_PORT: u16 = wire::DEFAULT_MASTER_PORT;

fn set_master_host(host: &str, port: u16) {
    let bytes = host.as_bytes();
    let n = bytes.len().min(254);
    unsafe {
        let dst = &mut *(&raw mut MASTER_HOST);
        dst[..n].copy_from_slice(&bytes[..n]);
        MASTER_HOST_LEN = n;
        MASTER_PORT = port;
    }
}

fn master_host() -> Option<(&'static str, u16)> {
    unsafe {
        let n = MASTER_HOST_LEN;
        if n == 0 {
            return None;
        }
        let ptr = (&raw const MASTER_HOST) as *const u8;
        let s = core::str::from_utf8(core::slice::from_raw_parts(ptr, n)).ok()?;
        Some((s, MASTER_PORT))
    }
}

fn read_cached_master(host: &str, port: u16) -> Option<Addr> {
    let mut buf = [0; 256];
    let contents = text(MASTER_CACHE, &mut buf)?;
    contents
        .lines()
        .find_map(|line| wire::parse_cache_entry(line, host, port))
}

fn write_cached_master(host: &str, port: u16, ip: Ipv4Addr) {
    let mut buf = halo_prof::StackBuf::<256>::new();
    let _ = writeln!(buf, "{host}:{port}={ip}");
    let _ = write_file(MASTER_CACHE, buf.as_str().as_bytes());
}

fn text<'a>(path: &str, buf: &'a mut [u8; 256]) -> Option<&'a str> {
    core::str::from_utf8(read_file(path, buf)?)
        .ok()
        .map(str::trim)
}
fn configured(s: &str) -> Option<Addr> {
    s.trim().parse().ok().filter(|a| wire::valid(*a))
}

pub fn configure(b: &mut Browser) {
    if !wire::ENABLED {
        return;
    }
    let mut buf = [0; 256];
    let setting = text(SWITCH, &mut buf).unwrap_or("");
    if wire::disabled(setting) {
        b.enabled = false;
        return;
    }
    b.scan.lan = !setting.eq_ignore_ascii_case("unicast");
    set_master_host("", 0);
    b.scan.master = None;
    match text(MASTER, &mut buf) {
        Some(raw)
            if wire::disabled(raw)
                || raw.eq_ignore_ascii_case("none")
                || raw.eq_ignore_ascii_case("lan") =>
        {
            trace_inet(false, "browser master disabled by master.txt");
        }
        Some(raw) => match wire::parse_endpoint(raw, wire::DEFAULT_MASTER_PORT) {
            Some(wire::Endpoint::Addr(addr)) => {
                b.scan.master = Some(addr);
            }
            Some(wire::Endpoint::Host { host, port }) => {
                set_master_host(host, port);
                b.scan.master = read_cached_master(host, port);
            }
            None => {
                trace_inet(false, "browser master.txt invalid; using default host");
                set_master_host(wire::DEFAULT_MASTER_HOST, wire::DEFAULT_MASTER_PORT);
                b.scan.master =
                    read_cached_master(wire::DEFAULT_MASTER_HOST, wire::DEFAULT_MASTER_PORT);
            }
        },
        None => {
            set_master_host(wire::DEFAULT_MASTER_HOST, wire::DEFAULT_MASTER_PORT);
            b.scan.master =
                read_cached_master(wire::DEFAULT_MASTER_HOST, wire::DEFAULT_MASTER_PORT);
        }
    }
    if let Some(list) = text(FAVORITES, &mut buf) {
        for (slot, addr) in b
            .scan
            .favorites
            .iter_mut()
            .zip(list.lines().filter_map(configured))
        {
            *slot = Some(addr);
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum DnsPhase {
    NotNeeded,
    PendingStart,
    Running,
    Done,
}

struct Session {
    stack: InetStack,
    since: u32,
    socket: Option<i32>,
    dns_phase: DnsPhase,
    any_reply: bool,
    fatal_errno: Option<i32>,
    traced_sends: u8,
    traced_recvs: u8,
    traced_recv_err: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        if self.dns_phase == DnsPhase::Running {
            dns::cancel();
        }
        if let Some(sock) = self.socket.take() {
            unsafe {
                sys::sceNetInetClose(sock);
            }
        }
    }
}
impl Session {
    fn try_warm_recovery(&mut self, b: &mut Browser, now: u32, reason: Error) -> Result<bool, Error> {
        if !self.stack.association.recover(Stage::Scanning, true, reason) {
            return Ok(false);
        }
        trace_inet(false, "browser retry stale Wi-Fi");
        if self.dns_phase == DnsPhase::Running {
            dns::cancel();
            self.dns_phase = DnsPhase::PendingStart;
        } else if master_host().is_some() && self.dns_phase == DnsPhase::Done {
            self.dns_phase = DnsPhase::PendingStart;
        }
        if let Some(sock) = self.socket.take() {
            unsafe {
                sys::sceNetInetClose(sock);
            }
        }
        self.fatal_errno = None;
        self.any_reply = false;
        self.stack.restart_discovery()?;
        self.since = now;
        b.scan.reset();
        b.notice = Some("RECONNECTING TO WI-FI");
        flush_trace_inet();
        Ok(true)
    }

    fn poll(&mut self, b: &mut Browser, cfg: &RelayConfig, now: u32) -> Result<(), Error> {
        check_wlan()?;
        let sock = if let Some(sock) = self.socket {
            let mut st = ApctlState::Disconnected;
            if unsafe { sys::sceNetApctlGetState(&mut st) } < 0 || !matches!(st, ApctlState::GotIp)
            {
                return Err(Error::LinkLost);
            }
            sock
        } else {
            if !self.stack.poll_ap(cfg, &mut self.since, now)? {
                return Ok(());
            }
            let sock = InetStack::datagram()?;
            let any = sys::sockaddr {
                sa_len: 16,
                sa_family: AF_INET as u8,
                sa_data: [0; 14],
            };
            let bind_rc = unsafe { sys::sceNetInetBind(sock, &any, 16) };
            trace_inet_rc("browser bind", bind_rc);
            if bind_rc < 0 {
                let errno = unsafe { sys::sceNetInetGetErrno() };
                trace_inet_rc("browser bind_errno", errno);
                unsafe {
                    sys::sceNetInetClose(sock);
                }
                return Err(Error::Sdk("UDP bind", errno));
            }
            self.socket = Some(sock);
            if b.scan.lan {
                let yes = 1i32;
                let rc = unsafe {
                    abi::sceNetInetSetsockopt(
                        sock,
                        SOL_SOCKET,
                        SO_BROADCAST,
                        (&yes as *const i32).cast(),
                        4,
                    )
                };
                trace_inet_rc("broadcast", rc);
            }
            b.notice = None;
            {
                let mut line = halo_prof::StackBuf::<128>::new();
                let _ = write!(
                    line,
                    "browser opened host={:?} master={:?} saved={:?} lan={}",
                    master_host().map(|(h, _)| h),
                    b.scan.master,
                    b.scan.saved,
                    b.scan.lan
                );
                trace_inet(false, line.as_str());
            }
            flush_trace_inet();
            sock
        };
        self.poll_dns(b);
        // Wait for async DNS to finish before starting the first sweep when we have no
        // cached master IP yet, so we don't burn sweep #1 and flash "NO SERVERS FOUND".
        let waiting_for_initial_dns =
            matches!(self.dns_phase, DnsPhase::PendingStart | DnsPhase::Running)
                && b.scan.master.is_none();
        let mut rx = [0; MAX_PACKET + 1];
        for _ in 0..32 {
            let mut addr = sys::sockaddr {
                sa_len: 16,
                sa_family: AF_INET as u8,
                sa_data: [0; 14],
            };
            let mut len = 16;
            let n = unsafe {
                abi::sceNetInetRecvfrom(
                    sock,
                    rx.as_mut_ptr().cast(),
                    rx.len(),
                    MSG_DONTWAIT,
                    &mut addr,
                    &mut len,
                )
            };
            if n < 0 {
                let err = unsafe { sys::sceNetInetGetErrno() };
                if !policy::would_block(err) {
                    if !self.traced_recv_err {
                        self.traced_recv_err = true;
                        trace_inet_rc("browser recv_errno", err);
                    }
                    if matches!(err, 9 | 114..=118) {
                        self.fatal_errno = Some(err);
                    }
                }
                break;
            }
            let d = addr.sa_data;
            let src = Addr::new(
                Ipv4Addr::new(d[2], d[3], d[4], d[5]),
                u16::from_be_bytes([d[0], d[1]]),
            );
            let valid_hdr = len >= 8 && addr.sa_family == AF_INET as u8 && (n as usize) <= MAX_PACKET;
            let ok = valid_hdr && b.scan.receive(now, src, &rx[..n as usize]);
            if ok {
                self.any_reply = true;
                self.fatal_errno = None;
            }
            if self.traced_recvs < 8 {
                self.traced_recvs += 1;
                let mut line = halo_prof::StackBuf::<128>::new();
                let _ = write!(
                    line,
                    "browser recv n={n} alen={len} fam={} src={src} ok={ok}",
                    addr.sa_family
                );
                trace_inet(false, line.as_str());
            }
        }
        if !waiting_for_initial_dns {
            let mut send_fatal = None;
            b.scan.tick(now, |dest, bytes| {
                let mut addr = sys::sockaddr {
                    sa_len: 16,
                    sa_family: AF_INET as u8,
                    sa_data: [0; 14],
                };
                addr.sa_data[..2].copy_from_slice(&dest.port().to_be_bytes());
                addr.sa_data[2..6].copy_from_slice(&dest.ip().octets());
                let rc = unsafe {
                    abi::sceNetInetSendto(
                        sock,
                        bytes.as_ptr().cast(),
                        bytes.len(),
                        MSG_DONTWAIT,
                        &addr,
                        16,
                    )
                };
                let err = if rc < 0 {
                    unsafe { sys::sceNetInetGetErrno() }
                } else {
                    0
                };
                if rc < 0 && !dest.ip().is_broadcast() && matches!(err, 9 | 114..=118) {
                    send_fatal = Some(err);
                }
                if self.traced_sends < 8 {
                    self.traced_sends += 1;
                    let mut line = halo_prof::StackBuf::<128>::new();
                    let _ = write!(
                        line,
                        "browser sendto {dest} len={} rc={rc} errno={err}",
                        bytes.len()
                    );
                    trace_inet(false, line.as_str());
                }
            });
            if send_fatal.is_some() {
                self.fatal_errno = send_fatal;
            }
            if let Some(err) = self.fatal_errno.take() {
                let reason = Error::Sdk("UDP send", err);
                if self.try_warm_recovery(b, now, reason)? {
                    return Ok(());
                }
                if err == 9 {
                    return Err(reason);
                }
            } else if !self.any_reply && b.scan.directory_offline() {
                if self.try_warm_recovery(b, now, Error::Timeout)? {
                    return Ok(());
                }
            }
        }
        b.sync();
        Ok(())
    }

    fn poll_dns(&mut self, b: &mut Browser) {
        let Some((host, port)) = master_host() else {
            return;
        };
        match self.dns_phase {
            DnsPhase::PendingStart => match dns::start(host) {
                Ok(true) => {
                    self.dns_phase = DnsPhase::Running;
                    if b.scan.master.is_none() {
                        b.notice = Some("RESOLVING SERVER ADDRESS");
                    }
                    let mut line = halo_prof::StackBuf::<128>::new();
                    let _ = write!(line, "browser dns start host={host}:{port}");
                    trace_inet(false, line.as_str());
                }
                Ok(false) => {
                    if b.scan.master.is_none() {
                        b.notice = Some("RESOLVING SERVER ADDRESS");
                    }
                }
                Err(_) => {
                    self.dns_phase = DnsPhase::Done;
                    if b.scan.master.is_none() {
                        b.notice = Some("DNS FAILED - SQUARE TO RETRY");
                    }
                }
            },
            DnsPhase::Running => match dns::poll() {
                dns::Status::Running => {
                    if b.scan.master.is_none() {
                        b.notice = Some("RESOLVING SERVER ADDRESS");
                    }
                }
                dns::Status::Resolved(ip) => {
                    self.dns_phase = DnsPhase::Done;
                    let addr = Addr::new(ip, port);
                    if b.scan.master != Some(addr) {
                        b.scan.master = Some(addr);
                        write_cached_master(host, port, ip);
                        b.scan.reset();
                    } else if b.scan.directory_offline() {
                        b.scan.reset();
                    }
                    b.notice = None;
                    let mut line = halo_prof::StackBuf::<128>::new();
                    let _ = write!(line, "browser dns ok {host}:{port} -> {ip}");
                    trace_inet(false, line.as_str());
                }
                dns::Status::Failed => {
                    self.dns_phase = DnsPhase::Done;
                    trace_inet_rc("browser dns fail", dns::last_rc());
                    if b.scan.master.is_some() {
                        trace_inet(false, "browser dns failed; using cached master");
                        b.notice = None;
                    } else {
                        b.notice = Some("DNS FAILED - SQUARE TO RETRY");
                    }
                }
                dns::Status::Idle => {
                    self.dns_phase = DnsPhase::PendingStart;
                }
            },
            DnsPhase::NotNeeded | DnsPhase::Done => {}
        }
    }
}

/// Lightweight non-blocking one-shot `HDIR` `VersionQuery` probe used when entering
/// the Online Lobby or returning to the Lobby after a match ends (closes its UDP socket
/// immediately after reply or timeout so zero sockets stay open during gameplay).
struct VersionProbe {
    socket: i32,
    master: Addr,
    started: u32,
    token: u64,
    attempts: u8,
}

impl Drop for VersionProbe {
    fn drop(&mut self) {
        unsafe {
            sys::sceNetInetClose(self.socket);
        }
    }
}

#[derive(Default)]
pub struct Driver {
    session: Option<Session>,
    version_probe: Option<VersionProbe>,
}
impl Driver {
    /// Trigger an immediate non-blocking `HDIR` `VersionQuery` to `halo-directory`
    /// (which refreshes against GitHub Releases and replies with `VersionReply`).
    /// Safe to call when entering the Online Lobby or returning from a finished match.
    pub fn trigger_version_check(&mut self, menu: &mut halo_menu::MenuState, now: u32) {
        self.version_probe = None;
        let b = &mut menu.server.browser;
        if !b.enabled {
            return;
        }
        let Some(master) = b.scan.master else {
            return;
        };
        if check_wlan().is_err() {
            return;
        }
        let mut st = ApctlState::Disconnected;
        if unsafe { sys::sceNetApctlGetState(&mut st) } < 0 || !matches!(st, ApctlState::GotIp) {
            return;
        }
        let Ok(sock) = InetStack::datagram() else {
            return;
        };
        let any = sys::sockaddr {
            sa_len: 16,
            sa_family: AF_INET as u8,
            sa_data: [0; 14],
        };
        if unsafe { sys::sceNetInetBind(sock, &any, 16) } < 0 {
            unsafe {
                sys::sceNetInetClose(sock);
            }
            return;
        }
        let token = ((now as u64) << 32) | 0x5645_5231u64; // "VER1"
        self.version_probe = Some(VersionProbe {
            socket: sock,
            master,
            started: now,
            token,
            attempts: 0,
        });
        trace_inet(false, "lobby version check triggered");
        self.poll_version_check(menu, now);
    }

    /// Poll an active one-shot Lobby/Post-Match `VersionQuery` probe (non-blocking).
    /// Sends at `t = 0 ms` (wakes GitHub fetch on `halo-directory`) and `+1200 ms`
    /// (picks up any freshly-published GitHub Release), then closes cleanly at `3500 ms`.
    pub fn poll_version_check(&mut self, menu: &mut halo_menu::MenuState, now: u32) {
        if menu.screen != halo_menu::MenuScreen::AdHocLobby {
            self.version_probe = None;
            return;
        }
        let Some(p) = self.version_probe.as_mut() else {
            return;
        };
        let age = now.wrapping_sub(p.started);
        if age >= 3_500 {
            self.version_probe = None;
            return;
        }
        let send_now = p.attempts == 0 || (p.attempts == 1 && age >= 1_200);
        if send_now {
            p.attempts += 1;
            let mut buf = [0u8; MAX_PACKET];
            let pkt = wire::encode(&mut buf, p.token, wire::Message::VersionQuery);
            let mut addr = sys::sockaddr {
                sa_len: 16,
                sa_family: AF_INET as u8,
                sa_data: [0; 14],
            };
            addr.sa_data[..2].copy_from_slice(&p.master.port().to_be_bytes());
            addr.sa_data[2..6].copy_from_slice(&p.master.ip().octets());
            let _ = unsafe {
                abi::sceNetInetSendto(
                    p.socket,
                    pkt.as_ptr().cast(),
                    pkt.len(),
                    MSG_DONTWAIT,
                    &addr,
                    16,
                )
            };
        }
        let mut rx = [0u8; MAX_PACKET + 1];
        for _ in 0..8 {
            let mut addr = sys::sockaddr {
                sa_len: 16,
                sa_family: AF_INET as u8,
                sa_data: [0; 14],
            };
            let mut len = 16;
            let n = unsafe {
                abi::sceNetInetRecvfrom(
                    p.socket,
                    rx.as_mut_ptr().cast(),
                    rx.len(),
                    MSG_DONTWAIT,
                    &mut addr,
                    &mut len,
                )
            };
            if n < 0 {
                break;
            }
            if len >= 8 && addr.sa_family == AF_INET as u8 && (n as usize) <= MAX_PACKET {
                let d = addr.sa_data;
                let src = Addr::new(
                    Ipv4Addr::new(d[2], d[3], d[4], d[5]),
                    u16::from_be_bytes([d[0], d[1]]),
                );
                if src == p.master {
                    if let Some((id, wire::Message::VersionReply(notice))) =
                        wire::decode(&rx[..n as usize])
                    {
                        if id == p.token {
                            menu.server.browser.scan.release_notice = Some(notice);
                            // Close right away once the follow-up post-GitHub reply has landed.
                            if p.attempts >= 2 {
                                self.version_probe = None;
                                return;
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn frame(&mut self, menu: &mut halo_menu::MenuState, now: u32) {
        let cfg = menu.server.endpoint;
        let b = &mut menu.server.browser;
        if !b.enabled || !b.open || menu.screen != halo_menu::MenuScreen::DedicatedServer {
            self.session = None;
            b.open = false;
            return;
        }
        self.version_probe = None;
        if b.favorites_dirty {
            let mut data = halo_prof::StackBuf::<160>::new();
            for addr in b.scan.favorites.iter().flatten() {
                let _ = writeln!(data, "{addr}");
            }
            b.favorites_dirty = false;
            if !write_file(FAVORITES, data.as_str().as_bytes()) {
                menu.set_status("FAVORITES SAVE FAILED");
                return;
            }
        }
        let result = (|| {
            if b.refresh {
                b.refresh = false;
                b.scan.saved = saved_server()
                    .map(|s| Addr::new(s.ip.into(), s.port))
                    .filter(|a| wire::valid(*a));
                // If Wi-Fi is still connecting, or the prior session never received a reply,
                // recreate the session/socket cleanly so [SQUARE] always recovers from stalls.
                let recycle = self.session.as_ref().is_some_and(|session| {
                    session.socket.is_none() || !session.any_reply || b.scan.directory_offline()
                });
                if recycle {
                    self.session = None;
                }
                if let Some(session) = &mut self.session {
                    b.notice = None;
                    if master_host().is_some() && session.dns_phase == DnsPhase::Done {
                        session.dns_phase = DnsPhase::PendingStart;
                    }
                } else {
                    let dns_phase = if master_host().is_some() {
                        DnsPhase::PendingStart
                    } else {
                        DnsPhase::NotNeeded
                    };
                    self.session = Some(Session {
                        stack: InetStack::open(&cfg, make_client_id(now))?,
                        since: now,
                        socket: None,
                        dns_phase,
                        any_reply: false,
                        fatal_errno: None,
                        traced_sends: 0,
                        traced_recvs: 0,
                        traced_recv_err: false,
                    });
                }
            }
            if let Some(s) = &mut self.session {
                s.poll(b, &cfg, now)?;
            }
            Ok::<(), Error>(())
        })();
        if let Err(e) = result {
            b.scan.reset();
            b.sync();
            b.notice = Some(match e {
                Error::WlanOff => "TURN ON WLAN THEN PRESS SQUARE",
                Error::Sdk("wifi profile", _) => "CHECK WI-FI PROFILE - SQUARE RETRY",
                Error::Timeout => "WI-FI TIMED OUT - SQUARE TO RETRY",
                _ => "WI-FI FAILED - SQUARE TO RETRY",
            });
            self.session = None;
            flush_trace_inet();
        }
    }
}
