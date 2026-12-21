//! In-memory registry. Only the observed source endpoint can be advertised.
//! Unverified heartbeats cannot overwrite or evict verified records.
use halo_net::directory::{self as wire, Info, Message::*, LIMIT, MAX_PACKET};
use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    time::{Duration, Instant},
};

const RATE_WINDOW_MS: u64 = 1_000;
const RATE_MAX_PPS: u16 = 20;
const RATE_MAX_IPS: usize = 1024;

#[derive(Default)]
struct Registry {
    live: BTreeMap<SocketAddrV4, (u64, Info)>,
    pending: BTreeMap<SocketAddrV4, (u64, u64, Info)>,
    rates: BTreeMap<Ipv4Addr, (u64, u16)>,
    secret: Option<Vec<u8>>,
    random: RandomState,
    sequence: u64,
}
impl Registry {
    fn with_secret(secret: Option<Vec<u8>>) -> Self {
        Self {
            secret: secret.filter(|s| !s.is_empty()),
            ..Self::default()
        }
    }

    fn allow_ip(&mut self, now: u64, ip: Ipv4Addr) -> bool {
        if let Some((start, count)) = self.rates.get_mut(&ip) {
            if now.saturating_sub(*start) >= RATE_WINDOW_MS {
                *start = now;
                *count = 1;
                return true;
            }
            if *count >= RATE_MAX_PPS {
                return false;
            }
            *count += 1;
            return true;
        }
        if self.rates.len() >= RATE_MAX_IPS {
            self.rates.retain(|_, (start, _)| now.saturating_sub(*start) < RATE_WINDOW_MS);
            if self.rates.len() >= RATE_MAX_IPS {
                return false;
            }
        }
        self.rates.insert(ip, (now, 1));
        true
    }

    fn expire(&mut self, now: u64) {
        self.live.retain(|_, (t, _)| now - *t < 45_000);
        self.pending.retain(|_, (t, _, _)| now - *t < 4_000);
        self.rates.retain(|_, (start, _)| now.saturating_sub(*start) < RATE_WINDOW_MS * 2);
    }

    fn receive<'a>(
        &mut self,
        now: u64,
        source: SocketAddrV4,
        packet: &[u8],
        out: &'a mut [u8; MAX_PACKET],
    ) -> Option<&'a [u8]> {
        if !wire::valid(source) || !self.allow_ip(now, *source.ip()) {
            return None;
        }
        self.expire(now);
        let (id, msg) = wire::decode(packet)?;
        match msg {
            Register(info)
                if !self.pending.contains_key(&source)
                    && (self.live.contains_key(&source)
                        || (self.live.len() < LIMIT && self.pending.len() < 4 * LIMIT)) =>
            {
                self.sequence = self.sequence.wrapping_add(1);
                let token = self.random.hash_one((source, self.sequence, now));
                self.pending.insert(source, (now, token, info));
                Some(wire::encode(out, token, Challenge))
            }
            Ack => {
                let (_, token, info) = *self.pending.get(&source)?;
                let expected = match self.secret.as_deref() {
                    Some(sec) => wire::sign_challenge(token, sec),
                    None => token,
                };
                if expected == id {
                    self.pending.remove(&source);
                    if self.live.len() < LIMIT || self.live.contains_key(&source) {
                        if self.live.insert(source, (now, info)).is_none() {
                            println!("Listed {} at {source}", info.title());
                        }
                    }
                }
                None
            }
            Query => Some(wire::encode_list(
                out,
                id,
                self.live.iter().map(|(&addr, &(_, info))| (addr, info)),
            )),
            _ => None,
        }
    }
}

fn main() -> Result<(), String> {
    let mut bind = "127.0.0.1:27450".to_owned();
    let mut secret = std::env::var("HALO_DIRECTORY_SECRET")
        .ok()
        .map(|s| s.trim().as_bytes().to_vec())
        .filter(|s| !s.is_empty());
    let mut args = std::env::args().skip(1);
    let mut enabled =
        wire::ENABLED && !std::env::var("HALO_DISCOVERY").is_ok_and(|v| wire::disabled(&v));
    while let Some(k) = args.next() {
        match k.as_str() {
            "--bind" => bind = args.next().ok_or("Missing --bind IP:PORT")?,
            "--secret" => {
                let s = args.next().ok_or("Missing --secret TOKEN")?;
                secret = (!s.trim().is_empty()).then(|| s.trim().as_bytes().to_vec());
            }
            "--no-discovery" => enabled = false,
            _ => return Err("Usage: halo-directory [--bind IP:PORT] [--secret TOKEN] [--no-discovery]".into()),
        }
    }
    if !enabled {
        println!("Discovery disabled");
        return Ok(());
    }
    let address: SocketAddrV4 = bind.parse().map_err(|_| "Expected IPv4:PORT")?;
    let socket = UdpSocket::bind(address).map_err(|e| e.to_string())?;
    socket
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|e| e.to_string())?;
    println!(
        "Directory listening {address} (auth={} rate_limit={}pps/ip)",
        if secret.is_some() { "required" } else { "open" },
        RATE_MAX_PPS
    );
    let mut registry = Registry::with_secret(secret);
    let origin = Instant::now();
    let mut buf = [0; MAX_PACKET + 1];
    let mut out = [0; MAX_PACKET];
    loop {
        let result = socket.recv_from(&mut buf);
        let now = origin.elapsed().as_millis() as u64;
        match result {
            Ok((n, SocketAddr::V4(src))) => {
                if let Some(bytes) = registry.receive(now, src, &buf[..n], &mut out) {
                    let _ = socket.send_to(bytes, src);
                }
            }
            Ok(_) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::BrokenPipe
                ) =>
            {
                registry.expire(now)
            }
            Err(e) => {
                eprintln!("Directory recv_from transient error (continuing): {e}");
                registry.expire(now);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo_net::lobby::*;
    #[test]
    fn source_challenge_expiry_and_refresh() {
        let mut r = Registry::default();
        let a = "127.0.0.1:27400".parse().unwrap();
        let b = "127.0.0.1:27401".parse().unwrap();
        let info = Info {
            name: *b"LOCAL SLAYER    ",
            region: 0,
            map: Map::BattleCreek,
            players: 1,
            capacity: 2,
            team: false,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
        };
        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        let mut register = [0; MAX_PACKET];
        let reg = wire::encode(&mut register, 0, Register(info));
        let (id, Challenge) = wire::decode(r.receive(0, a, reg, &mut rx).unwrap()).unwrap() else {
            panic!()
        };
        r.receive(1, b, wire::encode(&mut tx, id, Ack), &mut rx);
        r.receive(1, a, wire::encode(&mut tx, !id, Ack), &mut rx);
        assert!(r.live.is_empty());
        r.receive(2, a, wire::encode(&mut tx, id, Ack), &mut rx);
        let reply = r
            .receive(3, b, wire::encode(&mut tx, 456, Query), &mut rx)
            .unwrap();
        let Some((456, List(bytes))) = wire::decode(reply) else {
            panic!()
        };
        assert!(wire::entries(bytes).eq([(a, info)]));
        let (fresh, Challenge) = wire::decode(r.receive(15000, a, reg, &mut rx).unwrap()).unwrap()
        else {
            panic!()
        };
        r.receive(15001, a, wire::encode(&mut tx, id, Ack), &mut rx);
        assert_eq!(r.live[&a].0, 2);
        r.receive(15002, a, wire::encode(&mut tx, fresh, Ack), &mut rx);
        r.expire(60001);
        assert_eq!(r.live.len(), 1);
        r.expire(60002);
        assert!(r.live.is_empty());
        r.receive(60003, a, reg, &mut rx);
        r.expire(64003);
        assert!(r.pending.is_empty());
    }

    #[test]
    fn registration_secret_blocks_unauthorized_servers_and_rate_limits_floods() {
        let secret = b"super-secret-token";
        let mut r = Registry::with_secret(Some(secret.to_vec()));
        let srv = "127.0.0.1:27400".parse().unwrap();
        let client = "127.0.0.2:50000".parse().unwrap();
        let info = Info {
            name: *b"PROTECTED       ",
            region: 1,
            map: Map::BloodGulch,
            players: 0,
            capacity: 6,
            team: true,
            playing: false,
            open: true,
            minimum: GAME_VERSION,
            simulation: SIMULATION_REVISION,
        };
        let mut tx = [0; MAX_PACKET];
        let mut rx = [0; MAX_PACKET];
        let mut reg_buf = [0; MAX_PACKET];
        let reg = wire::encode(&mut reg_buf, 0, Register(info));

        let (token, Challenge) = wire::decode(r.receive(10, srv, reg, &mut rx).unwrap()).unwrap()
        else {
            panic!()
        };
        // Unsigned ack and wrong-secret ack must be rejected.
        r.receive(11, srv, wire::encode(&mut tx, token, Ack), &mut rx);
        r.receive(12, srv, wire::encode(&mut tx, wire::sign_challenge(token, b"wrong"), Ack), &mut rx);
        assert!(r.live.is_empty());

        // Correctly signed ack registers the server.
        let sig = wire::sign_challenge(token, secret);
        r.receive(13, srv, wire::encode(&mut tx, sig, Ack), &mut rx);
        assert_eq!(r.live.len(), 1);

        // Per-IP rate limiter caps queries at RATE_MAX_PPS within 1 second.
        let mut allowed = 0;
        for i in 0..(RATE_MAX_PPS as u64 + 10) {
            if r.receive(100 + i, client, wire::encode(&mut tx, i, Query), &mut rx).is_some() {
                allowed += 1;
            }
        }
        assert_eq!(allowed, RATE_MAX_PPS);
        // After the 1-second window resets, queries succeed again.
        assert!(r.receive(1200, client, wire::encode(&mut tx, 999, Query), &mut rx).is_some());
    }
}
