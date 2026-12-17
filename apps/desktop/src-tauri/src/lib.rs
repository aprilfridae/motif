//! Motif Desktop (Tauri 2) — embeds the local `motif-service` HTTP/SQLite catalog
//! server directly in-process so macOS, Windows, and Linux users launch a single
//! self-contained desktop app with zero background daemon setup.

use motif_service::{bind_listener, build_router, serve_router, ServiceConfig};
use std::sync::Mutex;
use tauri::Manager;

struct ApiBaseState(Mutex<String>);

#[tauri::command]
fn api_base(state: tauri::State<ApiBaseState>) -> String {
    state.0.lock().unwrap().clone()
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(ApiBaseState(Mutex::new(
            "http://127.0.0.1:47291".to_string(),
        )))
        .invoke_handler(tauri::generate_handler![api_base])
        .setup(|app| {
            let data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("motif"));
            let _ = std::fs::create_dir_all(&data_dir);

            let cfg = ServiceConfig {
                port: 47291,
                db_path: Some(data_dir.join("catalog.db")),
                demo_dir: None,
                static_dir: None,
                seed_demo_if_empty: false,
                prune_sample_dir: Some(data_dir.join("sample-workspace")),
                fallback_ephemeral_port: true,
            };

            let app_handle = app.handle().clone();
            let (tx, rx) = std::sync::mpsc::channel::<Result<String, String>>();

            std::thread::spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = tx.send(Err(e.to_string()));
                        return;
                    }
                };
                rt.block_on(async move {
                    let router = match build_router(&cfg) {
                        Ok(r) => r,
                        Err(e) => {
                            let _ = tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let listener = match bind_listener(&cfg).await {
                        Ok(l) => l,
                        Err(e) => {
                            let _ = tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let addr = match listener.local_addr() {
                        Ok(a) => a,
                        Err(e) => {
                            let _ = tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let base = format!("http://{addr}");
                    if let Some(state) = app_handle.try_state::<ApiBaseState>() {
                        if let Ok(mut guard) = state.0.lock() {
                            *guard = base.clone();
                        }
                    }
                    let _ = tx.send(Ok(base));
                    if let Err(e) = serve_router(listener, router).await {
                        eprintln!("motif embedded service stopped: {e}");
                    }
                });
            });

            match rx.recv_timeout(std::time::Duration::from_secs(10)) {
                Ok(Ok(base)) => eprintln!("Motif embedded catalog ready at {base}"),
                Ok(Err(err)) => eprintln!("Motif catalog startup error: {err}"),
                Err(_) => eprintln!("Motif catalog startup timed out (continuing in background)"),
            }

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Motif desktop application");
}
