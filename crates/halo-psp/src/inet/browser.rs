//! One unconnected socket while the list is visible. Close it before handing
//! the warm association back to the normal dedicated room flow.
use super::*;
use core::{
    fmt::Write,
    net::{Ipv4Addr, SocketAddrV4 as Addr},
};
use halo_menu::lobby::browser::Browser;
use halo_net::directory::{self as wire, MAX_PACKET};

const SWITCH: &[u8] = b"ms0:/PSP/GAME/HALO/discovery.txt\0";
const MASTER: &[u8] = b"ms0:/PSP/GAME/HALO/master.txt\0";
const FAVORITES: &[u8] = b"ms0:/PSP/GAME/HALO/favorites.txt\0";
const DEFAULT_MASTER: Addr = Addr::new(Ipv4Addr::new(173, 255, 236, 101), 27450);
const SO_BROADCAST: i32 = 0x20;

fn text<'a>(path: &'static [u8], buf: &'a mut [u8; 256]) -> Option<&'a str> {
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
    b.scan.master = text(MASTER, &mut buf)
        .and_then(configured)
        .or(Some(DEFAULT_MASTER));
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

struct Session {
    stack: InetStack,
    since: u32,
    socket: Option<i32>,
    traced_sends: u8,
    traced_recvs: u8,
    traced_recv_err: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        if let Some(sock) = self.socket.take() {
            unsafe {
                sys::sceNetInetClose(sock);
            }
        }
    }
}
impl Session {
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
            self.socket = Some(sock);
            let any = sys::sockaddr {
                sa_len: 16,
                sa_family: AF_INET as u8,
                sa_data: [0; 14],
            };
            let bind_rc = unsafe { sys::sceNetInetBind(sock, &any, 16) };
            trace_inet_rc("browser bind", bind_rc);
            if bind_rc < 0 {
                trace_inet_rc("browser bind_errno", unsafe { sys::sceNetInetGetErrno() });
            }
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
                    "browser opened master={:?} saved={:?} lan={}",
                    b.scan.master, b.scan.saved, b.scan.lan
                );
                trace_inet(false, line.as_str());
            }
            sock
        };
        let mut rx = [0; MAX_PACKET + 1];
        for _ in 0..12 {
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
                if !policy::would_block(err) && !self.traced_recv_err {
                    self.traced_recv_err = true;
                    trace_inet_rc("browser recv_errno", err);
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
            if self.traced_sends < 8 {
                self.traced_sends += 1;
                let err = if rc < 0 {
                    unsafe { sys::sceNetInetGetErrno() }
                } else {
                    0
                };
                let mut line = halo_prof::StackBuf::<128>::new();
                let _ = write!(
                    line,
                    "browser sendto {dest} len={} rc={rc} errno={err}",
                    bytes.len()
                );
                trace_inet(false, line.as_str());
            }
        });
        b.sync();
        Ok(())
    }
}

#[derive(Default)]
pub struct Driver(Option<Session>);
impl Driver {
    pub fn frame(&mut self, menu: &mut halo_menu::MenuState, now: u32) {
        let cfg = menu.server.endpoint;
        let b = &mut menu.server.browser;
        if !b.enabled || !b.open || menu.screen != halo_menu::MenuScreen::DedicatedServer {
            self.0 = None;
            b.open = false;
            return;
        }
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
                if let Some(session) = &self.0 {
                    if session.socket.is_some() {
                        b.notice = None;
                    }
                } else {
                    self.0 = Some(Session {
                        stack: InetStack::open(&cfg, make_client_id(now))?,
                        since: now,
                        socket: None,
                        traced_sends: 0,
                        traced_recvs: 0,
                        traced_recv_err: false,
                    });
                }
            }
            if let Some(s) = &mut self.0 {
                s.poll(b, &cfg, now)?;
            }
            Ok::<(), Error>(())
        })();
        if let Err(e) = result {
            b.scan.reset();
            b.sync();
            b.notice = Some(match e {
                Error::WlanOff => "TURN ON WLAN THEN PRESS SQUARE",
                Error::Timeout => "WI-FI TIMED OUT - SQUARE TO RETRY",
                _ => "WI-FI FAILED - SQUARE TO RETRY",
            });
            self.0 = None;
        }
    }
}
