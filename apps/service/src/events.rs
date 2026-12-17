//! Real-time Server-Sent Events (SSE) broadcast bus for Motif UI sync and auto-update notifications.

use serde_json::{json, Value};
use tokio::sync::broadcast;

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<String>,
}

impl EventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(64);
        Self { tx }
    }

    pub fn emit(&self, kind: &str, mut payload: Value) {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("kind".into(), json!(kind));
        } else {
            payload = json!({ "kind": kind, "data": payload });
        }
        let _ = self.tx.send(payload.to_string());
    }

    pub fn subscribe(&self) -> broadcast::Receiver<String> {
        self.tx.subscribe()
    }
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}
