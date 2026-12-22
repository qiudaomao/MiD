use crate::ai::{
    ActiveNoteSnapshot, execute_native_tool, load_workspace_state, mcp_tool_definitions,
};
use crate::todo::DEFAULT_TODO_FILENAME;
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

/// Handle a single MCP (Model Context Protocol) JSON-RPC 2.0 request line against `vault_root`.
/// Returns `Some(response_json)` for requests with an `id`, or `None` for notifications.
pub fn handle_mcp_request(vault_root: &Path, raw: &Value) -> Option<Value> {
    let id = raw.get("id").cloned();
    let method = raw.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let params = raw.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications (no id) require no response per JSON-RPC 2.0
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap();

    match method {
        "initialize" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "mid",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }
        })),
        "ping" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {}
        })),
        "tools/list" => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": mcp_tool_definitions()
            }
        })),
        "tools/call" => {
            let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let ws_state = load_workspace_state(vault_root);
            let active_note = ws_state.active_tab.as_ref().and_then(|rel| {
                let content = fs::read_to_string(vault_root.join(rel)).ok()?;
                Some(ActiveNoteSnapshot {
                    rel_path: rel.clone(),
                    content,
                })
            });

            let todo_file = ws_state
                .active_todo_rel
                .as_ref()
                .map(|r| vault_root.join(r))
                .unwrap_or_else(|| vault_root.join(DEFAULT_TODO_FILENAME));

            let mut modified_files = Vec::new();
            let mut todo_modified = false;
            let result_text = execute_native_tool(
                vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                tool_name,
                &args,
                &mut modified_files,
                &mut todo_modified,
            );

            let is_error = serde_json::from_str::<Value>(&result_text)
                .ok()
                .and_then(|v| v.get("error").cloned())
                .is_some();

            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [
                        {
                            "type": "text",
                            "text": result_text
                        }
                    ],
                    "isError": is_error
                }
            }))
        }
        other => Some(json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {
                "code": -32601,
                "message": format!("Method not found: {}", other)
            }
        })),
    }
}

/// Run MiD's native high-performance MCP server over stdio (newline-delimited JSON-RPC 2.0).
/// Usage: `mid --mcp [--vault /path/to/vault]`
pub fn run_stdio_server(vault_root: &Path) {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {}", e) }
                });
                let _ = writeln!(out, "{}", err_resp);
                let _ = out.flush();
                continue;
            }
        };

        if let Some(resp) = handle_mcp_request(vault_root, &parsed) {
            let _ = writeln!(out, "{}", resp);
            let _ = out.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::{OpenTabSnapshot, WorkspaceStateSnapshot, save_workspace_state};

    #[test]
    fn mcp_stdio_protocol_lists_and_executes_vault_and_open_tab_tools() {
        let tmp = std::env::temp_dir().join(format!("mid_mcp_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("hello.md"), "# Hello MCP\nFast native vault.\n").unwrap();

        save_workspace_state(
            &tmp,
            &WorkspaceStateSnapshot {
                active_tab: Some("hello.md".to_string()),
                active_todo_rel: None,
                open_tabs: vec![OpenTabSnapshot {
                    rel_path: "hello.md".to_string(),
                    kind: "Markdown".to_string(),
                    is_active: true,
                    dirty: false,
                }],
            },
        );

        // 1. initialize
        let init_resp = handle_mcp_request(
            &tmp,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        )
        .unwrap();
        assert_eq!(init_resp["result"]["serverInfo"]["name"], "mid");

        // 2. tools/list
        let list_resp = handle_mcp_request(
            &tmp,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} }),
        )
        .unwrap();
        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert!(tools.iter().any(|t| t["name"] == "get_open_tabs"));
        assert!(tools.iter().any(|t| t["name"] == "search_vault"));
        assert!(tools.iter().any(|t| t["name"] == "edit_note"));

        // 3. tools/call -> get_open_tabs
        let tabs_resp = handle_mcp_request(
            &tmp,
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": { "name": "get_open_tabs", "arguments": {} }
            }),
        )
        .unwrap();
        let text = tabs_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("hello.md"));
        assert_eq!(tabs_resp["result"]["isError"], false);

        // 4. tools/call -> get_active_note
        let active_resp = handle_mcp_request(
            &tmp,
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "get_active_note", "arguments": {} }
            }),
        )
        .unwrap();
        let active_text = active_resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(active_text.contains("Hello MCP"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
