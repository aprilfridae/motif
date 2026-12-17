//! Scoped, read-only Motif MCP server (Milestone C3).
//!
//! Exposes five read tools over JSON-RPC 2.0 stdio:
//! - `motif_search`
//! - `motif_inspect`
//! - `motif_links`
//! - `motif_excerpt`
//! - `motif_status`
//!
//! Security invariants:
//! - Grant revocation is rechecked before EVERY call and page.
//! - Unauthorized or revoked calls return a generic unavailable response
//!   indistinguishable from an unknown ID.
//! - Out-of-scope paths, counts, and excerpts are never leaked.
//! - Logs go strictly to stderr, never stdout.

use broker::{Broker, BrokerError, Grant, SearchParams};
use serde_json::{json, Value};

pub const PROTOCOL_VERSION: &str = "2026-07-28";
pub const MAX_EXCERPT_CHARS: usize = 2000;

pub struct McpServer<'a> {
    broker: &'a Broker,
    grant: Grant,
}

impl<'a> McpServer<'a> {
    pub fn new(broker: &'a Broker, grant: Grant) -> Self {
        Self { broker, grant }
    }

    pub fn revoke(&mut self) {
        self.grant.revoked = true;
        self.grant.epoch += 1;
    }

    pub fn update_grant(&mut self, grant: Grant) {
        self.grant = grant;
    }

    pub fn handle_jsonrpc(&self, req: &Value) -> Value {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        match method {
            "initialize" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "protocolVersion": PROTOCOL_VERSION,
                    "serverInfo": { "name": "motif-mcp", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "tools": {} }
                }
            }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                match self.call_tool(name, &args) {
                    Ok(payload) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": serde_json::to_string(&payload).unwrap_or_default() }],
                            "structuredContent": payload
                        }
                    }),
                    Err(msg) => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": msg }]
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": "method not found" }
            }),
        }
    }

    pub fn call_tool(&self, name: &str, args: &Value) -> std::result::Result<Value, String> {
        if self.grant.revoked {
            // Indistinguishable generic unavailable response!
            return Err("unavailable".into());
        }
        match name {
            "motif_search" => {
                let q = args.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(20)
                    .clamp(1, 50) as usize;
                let cursor = args
                    .get("cursor")
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let kind = args.get("kind").and_then(|v| v.as_str()).map(String::from);
                let res = self
                    .broker
                    .search(
                        &self.grant,
                        &SearchParams {
                            q,
                            kind,
                            limit,
                            cursor,
                            ..Default::default()
                        },
                    )
                    .map_err(|_| "unavailable".to_string())?;
                let items: Vec<Value> = res
                    .items
                    .into_iter()
                    .map(|it| {
                        json!({
                            "revision": it.revision_id,
                            "display": it.display_name,
                            "kind": it.kind,
                            "why": it.why,
                            "availability": it.availability,
                            "source": "untrusted_catalog_metadata"
                        })
                    })
                    .collect();
                Ok(json!({
                    "items": items,
                    "next_cursor": res.next_cursor,
                    "total_authorized": res.total
                }))
            }
            "motif_inspect" => {
                let rev = args
                    .get("revision")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "unavailable".to_string())?;
                let detail = self
                    .broker
                    .inspect(&self.grant, rev)
                    .map_err(|_| "unavailable".to_string())?;
                Ok(json!({
                    "revision": detail.item.revision_id,
                    "display": detail.item.display_name,
                    "kind": detail.item.kind,
                    "availability": detail.item.availability,
                    "size_bytes": detail.item.size_bytes,
                    "metadata": detail.item.metadata,
                    "source": "untrusted_catalog_metadata"
                }))
            }
            "motif_links" => {
                let rev = args
                    .get("revision")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "unavailable".to_string())?;
                let direction = args
                    .get("direction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("both");
                let relation = args.get("relation").and_then(|v| v.as_str());
                let limit = args
                    .get("limit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(50)
                    .clamp(1, 50) as usize;
                let detail = self
                    .broker
                    .inspect(&self.grant, rev)
                    .map_err(|_| "unavailable".to_string())?;
                let mut edges = Vec::new();
                if direction == "incoming" || direction == "both" {
                    edges.extend(detail.incoming);
                }
                if direction == "outgoing" || direction == "both" {
                    edges.extend(detail.outgoing);
                }
                let neighbors: Vec<Value> = edges
                    .into_iter()
                    .filter(|e| relation.is_none_or(|rel| e.verb == rel))
                    .take(limit)
                    .map(|e| {
                        json!({
                            "direction": e.direction,
                            "relation": e.verb,
                            "status": e.status,
                            "peer_revision": e.peer_revision_id,
                            "peer_display": e.peer_display,
                            "evidence": e.evidence,
                            "anchor": e.anchor,
                            "resolved": e.peer_resolved,
                            "online": e.peer_online
                        })
                    })
                    .collect();
                Ok(json!({
                    "revision": rev,
                    "neighbors": neighbors
                }))
            }
            "motif_excerpt" => {
                if !self.grant.allow_excerpts {
                    return Err("unavailable".into());
                }
                let rev = args
                    .get("revision")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| "unavailable".to_string())?;
                let max_chars = args
                    .get("max_chars")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(MAX_EXCERPT_CHARS as u64)
                    .min(MAX_EXCERPT_CHARS as u64) as usize;
                let detail = self
                    .broker
                    .inspect(&self.grant, rev)
                    .map_err(|e| match e {
                        BrokerError::Unavailable => "unavailable".to_string(),
                        _ => "unavailable".to_string(),
                    })?;
                let combined: String = detail
                    .segments
                    .iter()
                    .map(|s| s.summary.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let clipped: String = combined.chars().take(max_chars).collect();
                Ok(json!({
                    "revision": rev,
                    "excerpt": clipped,
                    "source": "untrusted_document_content"
                }))
            }
            "motif_status" => {
                let status = self
                    .broker
                    .status(&self.grant)
                    .map_err(|_| "unavailable".to_string())?;
                let collections: Vec<Value> = status
                    .roots
                    .into_iter()
                    .map(|r| {
                        json!({
                            "id": r.id,
                            "label": r.label,
                            "online": r.online,
                            "file_count": r.file_count
                        })
                    })
                    .collect();
                Ok(json!({
                    "collections": collections,
                    "allow_excerpts": self.grant.allow_excerpts,
                    "indexing_percent": status.indexing.percent
                }))
            }
            _ => Err("unavailable".into()),
        }
    }
}

pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "motif_search",
            "description": "Search authorized Motif collections using exact IDs, phrases, and structured filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "kind": { "type": "string" },
                    "cursor": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                }
            }
        },
        {
            "name": "motif_inspect",
            "description": "Inspect authorized metadata for a specific revision ID.",
            "inputSchema": {
                "type": "object",
                "required": ["revision"],
                "properties": { "revision": { "type": "string" } }
            }
        },
        {
            "name": "motif_links",
            "description": "List one-hop authorized provenance neighbors for a revision.",
            "inputSchema": {
                "type": "object",
                "required": ["revision"],
                "properties": {
                    "revision": { "type": "string" },
                    "direction": { "type": "string", "enum": ["incoming", "outgoing", "both"] },
                    "relation": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                }
            }
        },
        {
            "name": "motif_excerpt",
            "description": "Return a bounded text excerpt when excerpts are explicitly enabled in the grant.",
            "inputSchema": {
                "type": "object",
                "required": ["revision"],
                "properties": {
                    "revision": { "type": "string" },
                    "max_chars": { "type": "integer", "minimum": 1, "maximum": 2000 }
                }
            }
        },
        {
            "name": "motif_status",
            "description": "Show granted collections and indexing readiness without exposing unauthorized roots.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}
