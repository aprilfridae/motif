//! Motif Desktop (Tauri 2) — embeds the local `motif-service` HTTP/SQLite catalog
//! server directly in-process so macOS, Windows, and Linux users launch a single
//! self-contained desktop app with zero background daemon setup, plus instant LAN/Tailscale
//! UI sync and verified auto-updates.

use motif_service::{bind_listener, build_router, serve_router, ServiceConfig};
use std::sync::{Arc, Mutex};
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

            let bundled_ui = app.path().resource_dir().ok().and_then(|res| {
                [res.join("ui"), res.join("_up_").join("dist"), res.join("dist")]
                    .into_iter()
                    .find(|p| p.join("index.html").is_file())
            });

            let app_for_exit = app.handle().clone();
            let cfg = ServiceConfig {
                bind_addr: [127, 0, 0, 1],
                port: 47291,
                db_path: Some(data_dir.join("catalog.db")),
                data_dir: Some(data_dir.clone()),
                demo_dir: None,
                static_dir: bundled_ui.clone(),
                seed_demo_if_empty: false,
                prune_sample_dir: Some(data_dir.join("sample-workspace")),
                fallback_ephemeral_port: true,
                is_sync_host: false,
                start_background_tasks: true,
                shutdown_hook: Some(Arc::new(move || {
                    app_for_exit.exit(0);
                })),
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
                Ok(Ok(base)) => {
                    eprintln!("Motif embedded catalog ready at {base}");
                    // In packaged desktop builds, serve the UI from our embedded localhost server
                    // so verified `ui-live` bundles take effect immediately without modifying the
                    // signed app bundle. Tauri IPC remains active via `capabilities/default.json`.
                    if !cfg!(debug_assertions) && bundled_ui.is_some() {
                        if let Some(win) = app.get_webview_window("main") {
                            if let Ok(parsed) = url::Url::parse(&format!("{base}/")) {
                                if let Err(e) = win.navigate(parsed) {
                                    eprintln!("Motif UI navigate fallback to bundled assets: {e}");
                                }
                            }
                        }
                    }
                }
                Ok(Err(err)) => eprintln!("Motif catalog startup error: {err}"),
                Err(_) => eprintln!("Motif catalog startup timed out (continuing in background)"),
            }

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Motif desktop application");
}
