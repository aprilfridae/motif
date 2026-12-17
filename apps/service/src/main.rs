//! Motif local service (`motifd`) CLI entrypoint.

use motif_service::{run_server, ServiceConfig};
use std::path::PathBuf;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let mut cfg = ServiceConfig::default();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                if let Some(p) = args.next() {
                    cfg.port = p.parse().unwrap_or(47291);
                }
            }
            "--db" => cfg.db_path = args.next().map(PathBuf::from),
            "--demo-north" => cfg.demo_dir = args.next().map(PathBuf::from),
            "--seed-if-empty" => cfg.seed_demo_if_empty = true,
            "--static-dir" => cfg.static_dir = args.next().map(PathBuf::from),
            _ => {}
        }
    }

    if let Err(err) = run_server(cfg).await {
        eprintln!("motifd failed: {err}");
        std::process::exit(1);
    }
}
