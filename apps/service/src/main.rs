//! Motif local service (`motifd`) CLI entrypoint.

use motif_service::{run_server, ServiceConfig};
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut cfg = ServiceConfig::default();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                if let Some(ip) = args.next() {
                    if let Ok(v4) = ip.parse::<std::net::Ipv4Addr>() {
                        cfg.bind_addr = v4.octets();
                    }
                }
            }
            "--port" => {
                if let Some(p) = args.next() {
                    cfg.port = p.parse().unwrap_or(47291);
                }
            }
            "--db" => cfg.db_path = args.next().map(PathBuf::from),
            "--data-dir" => cfg.data_dir = args.next().map(PathBuf::from),
            "--demo-north" => cfg.demo_dir = args.next().map(PathBuf::from),
            "--seed-if-empty" => cfg.seed_demo_if_empty = true,
            "--static-dir" => cfg.static_dir = args.next().map(PathBuf::from),
            "--sync-host" => cfg.is_sync_host = true,
            _ => {}
        }
    }

    if let Err(err) = run_server(cfg).await {
        eprintln!("motifd failed: {err}");
        std::process::exit(1);
    }
}
