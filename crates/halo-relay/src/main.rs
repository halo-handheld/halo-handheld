use halo_net::relay::DEFAULT_PORT;
use halo_relay::RelayServer;
use std::env;
use std::net::UdpSocket;

fn detect_lan_ip() -> String {
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0") {
        if s.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = s.local_addr() {
                return local.ip().to_string();
            }
        }
    }
    "127.0.0.1".to_string()
}

fn main() {
    let mut bind = format!("0.0.0.0:{DEFAULT_PORT}");
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--bind" {
            if let Some(val) = args.next() {
                bind = val;
            }
        } else if arg == "--port" {
            if let Some(val) = args.next() {
                bind = format!("0.0.0.0:{val}");
            }
        }
    }
    let mut server = match RelayServer::bind(&bind, true) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("[relay] Failed to bind {bind}: {e}");
            std::process::exit(1);
        }
    };
    let port = server.local_addr().map(|a| a.port()).unwrap_or(DEFAULT_PORT);
    let lan_ip = detect_lan_ip();
    println!("[relay] Halo Handheld Dedicated UDP Relay listening on {bind}");
    println!("[relay] Put '{lan_ip}:{port}' in ms0:/PSP/GAME/HALO/relay.txt on PSP/PPSSPP");
    println!("[relay] Disable atpro.prx on PSP for full 64 MB RAM mode!");
    if let Err(e) = server.run_forever() {
        eprintln!("[relay] Server stopped with error: {e}");
        std::process::exit(1);
    }
}
