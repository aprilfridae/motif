use broker::{Broker, Grant};
use motif_mcp::McpServer;
use serde_json::Value;
use std::io::{self, BufRead, Write};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut db_path: Option<String> = None;
    let mut roots: Vec<String> = Vec::new();
    let mut allow_excerpts = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--db" => db_path = args.next(),
            "--root" => {
                if let Some(r) = args.next() {
                    roots.push(r);
                }
            }
            "--allow-excerpts" => allow_excerpts = true,
            _ => {}
        }
    }
    let broker = match db_path {
        Some(p) => Broker::open(p).expect("open db"),
        None => Broker::open_in_memory().expect("open memory db"),
    };
    if roots.is_empty() {
        roots = broker.all_root_ids().unwrap_or_default();
    }
    let grant = Grant {
        id: "mcp-stdio".into(),
        label: "MCP Agent".into(),
        allowed_roots: roots,
        allow_excerpts,
        allow_paths: false,
        epoch: 1,
        revoked: false,
    };
    let server = McpServer::new(&broker, grant);
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => server.handle_jsonrpc(&req),
            Err(_) => serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": "parse error" }
            }),
        };
        let _ = writeln!(stdout, "{resp}");
        let _ = stdout.flush();
    }
}
