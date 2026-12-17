//! Milestone C3 acceptance test (`revoked_grant`):
//! - Verifies scoped `motif_search`, `motif_links`, `motif_status`
//! - Verifies out-of-scope roots and hidden copies are NEVER leaked (neither path nor count!)
//! - Verifies `motif_excerpt` is blocked when `allow_excerpts == false`
//! - Verifies revoking a grant mid-pagination immediately returns a generic unavailable
//!   error indistinguishable from an unknown revision ID!

use broker::{seed_north_fixture, Broker, Grant};
use motif_mcp::McpServer;
use serde_json::json;
use tempfile::tempdir;

#[test]
fn revoked_grant() {
    let tmp = tempdir().expect("tempdir");
    let broker = Broker::open_in_memory().expect("broker");
    seed_north_fixture(
        &broker,
        &tmp.path().join("studio_ssd"),
        &tmp.path().join("archive_usb"),
    )
    .expect("seed north");

    // Grant ONLY "studio" with excerpts disabled and paths redacted
    let grant = Grant {
        id: "agent-north".into(),
        label: "Music Supervisor Agent".into(),
        allowed_roots: vec!["studio".into()],
        allow_excerpts: false,
        allow_paths: false,
        epoch: 1,
        revoked: false,
    };
    let mut mcp = McpServer::new(&broker, grant);

    // 1. motif_status exposes ONLY "studio", never "archive"
    let status = mcp.call_tool("motif_status", &json!({})).expect("status");
    let cols = status["collections"].as_array().unwrap();
    assert_eq!(cols.len(), 1);
    assert_eq!(cols[0]["id"], "studio");

    // 2. Search for Hat_crisp_02 finds studio's copy; archive's copy is invisible!
    let search_res = mcp
        .call_tool("motif_search", &json!({ "text": "Hat_crisp_02", "limit": 10 }))
        .expect("search");
    let items = search_res["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["display"], "Hat_crisp_02.wav");
    let hat_rev = items[0]["revision"].as_str().unwrap().to_string();

    // 3. motif_links returns North mix.flp incoming reference without leaking raw OS path
    let links = mcp
        .call_tool(
            "motif_links",
            &json!({ "revision": hat_rev, "direction": "incoming", "relation": "references", "limit": 10 }),
        )
        .expect("links");
    let neighbors = links["neighbors"].as_array().unwrap();
    assert_eq!(neighbors.len(), 1);
    assert_eq!(neighbors[0]["peer_display"], "North mix.flp");
    assert!(!links.to_string().contains("studio_ssd"));

    // 4. motif_excerpt is denied when allow_excerpts == false
    let excerpt_err = mcp
        .call_tool("motif_excerpt", &json!({ "revision": hat_rev }))
        .unwrap_err();
    assert_eq!(excerpt_err, "unavailable");

    // 5. Begin paginated search (limit=2), get cursor, then REVOKE grant mid-pagination!
    let page1 = mcp
        .call_tool("motif_search", &json!({ "text": "", "limit": 2 }))
        .expect("page1");
    let cursor = page1["next_cursor"].as_str().expect("expected next_cursor").to_string();

    // Also capture error message for an unknown ID BEFORE revocation
    let unknown_err = mcp
        .call_tool("motif_inspect", &json!({ "revision": "nonexistent-rev-999" }))
        .unwrap_err();

    mcp.revoke();

    // Replaying pagination or inspecting known revision MUST return identical generic error!
    let revoked_page2 = mcp
        .call_tool("motif_search", &json!({ "text": "", "limit": 2, "cursor": cursor }))
        .unwrap_err();
    let revoked_links = mcp
        .call_tool("motif_links", &json!({ "revision": hat_rev, "direction": "incoming" }))
        .unwrap_err();
    assert_eq!(revoked_page2, unknown_err);
    assert_eq!(revoked_links, unknown_err);
}
