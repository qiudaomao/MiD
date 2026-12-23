use crate::ai::{
    ActiveNoteSnapshot, AiChatMessage, AiRole, append_chat_message, delete_chat_session,
    execute_native_tool, fetch_available_models, list_chat_sessions, load_chat_session,
    load_workspace_state, new_session_id, run_agent_turn,
};
use crate::config::AiConfig;
use crate::mcp::handle_mcp_request;
use crate::todo::DEFAULT_TODO_FILENAME;
use chrono::Local;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const WEBUI_HTML: &str = include_str!("webui.html");

/// Generate a cryptographically random, URL-safe Bearer token for HTTP / MCP access.
pub fn generate_bearer_token() -> String {
    format!("mid_{}", uuid::Uuid::new_v4().simple())
}

/// Live shared state for the embedded or standalone MiD HTTP + WebUI + MCP server.
pub struct HttpServerState {
    pub vault_root: Mutex<PathBuf>,
    pub device_name: Mutex<String>,
    pub token: Mutex<String>,
    pub webui_enabled: AtomicBool,
    pub webui_username: Mutex<String>,
    pub webui_password: Mutex<String>,
    /// OpenAI-compatible AI config kept strictly on the server machine (never sent raw to clients).
    pub ai_config: Mutex<AiConfig>,
    /// Active authenticated WebUI session IDs (issued by `POST /api/auth/login`).
    pub sessions: Mutex<HashSet<String>>,
    /// Queue of vault relative paths modified/created/deleted by remote HTTP/WebUI clients,
    /// drained by the MiD GUI for instant live hot-reload.
    pub changed_files: Mutex<Vec<String>>,
    pub todo_modified: AtomicBool,
}

impl HttpServerState {
    pub fn new(
        vault_root: PathBuf,
        device_name: String,
        token: String,
        webui_enabled: bool,
        webui_username: String,
        webui_password: String,
        ai_config: AiConfig,
    ) -> Self {
        Self {
            vault_root: Mutex::new(vault_root),
            device_name: Mutex::new(device_name),
            token: Mutex::new(token),
            webui_enabled: AtomicBool::new(webui_enabled),
            webui_username: Mutex::new(webui_username),
            webui_password: Mutex::new(webui_password),
            ai_config: Mutex::new(ai_config),
            sessions: Mutex::new(HashSet::new()),
            changed_files: Mutex::new(Vec::new()),
            todo_modified: AtomicBool::new(false),
        }
    }

    pub fn update_context(
        &self,
        vault_root: PathBuf,
        device_name: String,
        token: String,
        webui_enabled: bool,
        webui_username: String,
        webui_password: String,
        ai_config: AiConfig,
    ) {
        if let Ok(mut v) = self.vault_root.lock() {
            *v = vault_root;
        }
        if let Ok(mut d) = self.device_name.lock() {
            *d = device_name;
        }
        if let Ok(mut t) = self.token.lock() {
            *t = token;
        }
        self.webui_enabled.store(webui_enabled, Ordering::SeqCst);
        let mut creds_changed = false;
        if let Ok(mut u) = self.webui_username.lock() {
            if *u != webui_username {
                *u = webui_username;
                creds_changed = true;
            }
        }
        if let Ok(mut p) = self.webui_password.lock() {
            if *p != webui_password {
                *p = webui_password;
                creds_changed = true;
            }
        }
        if creds_changed {
            // Invalidate existing WebUI sessions when username or password changes
            if let Ok(mut s) = self.sessions.lock() {
                s.clear();
            }
        }
        if let Ok(mut ai) = self.ai_config.lock() {
            *ai = ai_config;
        }
    }

    pub fn drain_changes(&self) -> (Vec<String>, bool) {
        let files = self
            .changed_files
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        let todo = self.todo_modified.swap(false, Ordering::SeqCst);
        (files, todo)
    }

    fn record_changes(&self, modified: Vec<String>, todo_mod: bool) {
        if !modified.is_empty() {
            if let Ok(mut q) = self.changed_files.lock() {
                for f in modified {
                    if !q.contains(&f) {
                        q.push(f);
                    }
                }
            }
        }
        if todo_mod {
            self.todo_modified.store(true, Ordering::SeqCst);
        }
    }
}

/// Handle to a running background HTTP server thread. Dropping or calling `stop()` shuts it down cleanly.
pub struct HttpServerHandle {
    pub bind_addr: String,
    pub state: Arc<HttpServerState>,
    stop_flag: Arc<AtomicBool>,
}

impl HttpServerHandle {
    pub fn stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        // Nudge non-blocking/blocking accept loop if needed
        let _ = TcpStream::connect(&self.bind_addr);
    }
}

impl Drop for HttpServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Start MiD's native zero-bloat HTTP + Streamable MCP server in a background thread.
pub fn spawn_http_server(
    bind_addr: &str,
    state: Arc<HttpServerState>,
) -> Result<HttpServerHandle, String> {
    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("Failed to bind HTTP server on {}: {}", bind_addr, e))?;
    let actual_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| bind_addr.to_string());
    let _ = listener.set_nonblocking(true);

    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_bg = stop_flag.clone();
    let state_bg = state.clone();

    thread::spawn(move || {
        while !stop_bg.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let st = state_bg.clone();
                    thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
                        handle_connection(stream, &st);
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(35));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    });

    Ok(HttpServerHandle {
        bind_addr: actual_addr,
        state,
        stop_flag,
    })
}

/// Blocking foreground HTTP + WebUI + AI + MCP server for `mid-cli serve` / `mid --serve`.
pub fn run_http_server_blocking(
    bind_addr: &str,
    vault_root: PathBuf,
    device_name: String,
    token: String,
    webui_enabled: bool,
    webui_username: String,
    webui_password: String,
    ai_config: AiConfig,
) -> Result<(), String> {
    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("Failed to bind HTTP server on {}: {}", bind_addr, e))?;
    let actual = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| bind_addr.to_string());
    let has_auth = !token.trim().is_empty() || !webui_password.is_empty();
    let state = Arc::new(HttpServerState::new(
        vault_root.clone(),
        device_name.clone(),
        token,
        webui_enabled,
        webui_username,
        webui_password,
        ai_config,
    ));
    eprintln!(
        "MiD HTTP & MCP server listening on http://{} (device: {}, vault: {}, webui: {}, auth: {})",
        actual,
        device_name,
        vault_root.display(),
        if webui_enabled { "on" } else { "off" },
        if has_auth { "enabled" } else { "off" }
    );
    for stream in listener.incoming().flatten() {
        let st = state.clone();
        thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(120)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(120)));
            handle_connection(stream, &st);
        });
    }
    Ok(())
}

struct ParsedHttpRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: String,
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn parse_query_string(qs: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in qs.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn read_http_request(stream: &TcpStream) -> Option<ParsedHttpRequest> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return None;
    }
    let method = parts[0].to_ascii_uppercase();
    let raw_target = parts[1];
    let (raw_path, query) = match raw_target.split_once('?') {
        Some((p, qs)) => (p.to_string(), parse_query_string(qs)),
        None => (raw_target.to_string(), HashMap::new()),
    };

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
        .min(16 * 1024 * 1024);

    let mut body_bytes = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body_bytes).ok()?;
    }
    let body = String::from_utf8_lossy(&body_bytes).to_string();

    Some(ParsedHttpRequest {
        method,
        path: percent_decode(&raw_path),
        query,
        headers,
        body,
    })
}

fn write_response_with_headers(
    stream: &mut TcpStream,
    status: u16,
    reason: &str,
    content_type: &str,
    extra_headers: &str,
    body: &str,
) {
    let resp = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: Content-Type, Authorization\r\nAccess-Control-Allow-Methods: GET, POST, PUT, PATCH, DELETE, OPTIONS\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        reason,
        content_type,
        extra_headers,
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn write_json_response(stream: &mut TcpStream, status: u16, reason: &str, body: &str) {
    write_response_with_headers(
        stream,
        status,
        reason,
        "application/json; charset=utf-8",
        "",
        body,
    );
}

fn extract_cookie_session(req: &ParsedHttpRequest) -> Option<String> {
    let cookie_hdr = req.headers.get("cookie")?;
    for pair in cookie_hdr.split(';') {
        if let Some((k, v)) = pair.trim().split_once('=') {
            if k.trim() == "mid_session" {
                let val = v.trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn is_auth_required(token: &str, webui_password: &str) -> bool {
    !token.trim().is_empty() || !webui_password.is_empty()
}

fn check_auth(
    req: &ParsedHttpRequest,
    expected_token: &str,
    webui_password: &str,
    sessions: &Mutex<HashSet<String>>,
) -> bool {
    if !is_auth_required(expected_token, webui_password) {
        return true;
    }
    let exp_tok = expected_token.trim();

    if let Some(auth) = req.headers.get("authorization") {
        let provided = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
            .unwrap_or(auth)
            .trim();
        if (!exp_tok.is_empty() && provided == exp_tok)
            || (!webui_password.is_empty() && provided == webui_password)
        {
            return true;
        }
        if let Ok(guard) = sessions.lock() {
            if guard.contains(provided) {
                return true;
            }
        }
    }
    if let Some(tok) = req.query.get("token") {
        let t = tok.trim();
        if (!exp_tok.is_empty() && t == exp_tok)
            || (!webui_password.is_empty() && t == webui_password)
        {
            return true;
        }
    }
    if let Some(sid) = extract_cookie_session(req) {
        if let Ok(guard) = sessions.lock() {
            if guard.contains(&sid) {
                return true;
            }
        }
    }
    false
}

fn safe_delete_note(vault_root: &Path, rel_path: &str) -> Result<String, String> {
    let clean = rel_path.trim().replace('\\', "/").trim_start_matches('/').to_string();
    if clean.is_empty() {
        return Err("Empty path".to_string());
    }
    for comp in Path::new(&clean).components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!("Invalid relative path: {}", rel_path));
        }
    }
    let abs = vault_root.join(&clean);
    if !abs.exists() {
        return Err(format!("File not found: {}", clean));
    }
    fs::remove_file(&abs).map_err(|e| format!("Failed deleting {}: {}", clean, e))?;
    Ok(clean)
}

fn handle_connection(mut stream: TcpStream, state: &HttpServerState) {
    let Some(req) = read_http_request(&stream) else {
        return;
    };

    if req.method == "OPTIONS" {
        write_json_response(&mut stream, 204, "No Content", "");
        return;
    }

    let vault_root = state
        .vault_root
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| PathBuf::from("."));
    let device_name = state
        .device_name
        .lock()
        .map(|g| g.clone())
        .unwrap_or_else(|_| "MiD".to_string());
    let token = state
        .token
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let webui_enabled = state.webui_enabled.load(Ordering::SeqCst);
    let webui_username = state
        .webui_username
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let webui_password = state
        .webui_password
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let auth_req = is_auth_required(&token, &webui_password);
    let username_req = !webui_username.trim().is_empty();
    let vault_name = vault_root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Vault");

    // 1. Serve built-in WebUI SPA at `/` when enabled
    if req.method == "GET" && (req.path == "/" || req.path == "/index.html") {
        if webui_enabled {
            write_response_with_headers(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                "Cache-Control: no-store\r\n",
                WEBUI_HTML,
            );
        } else {
            write_json_response(
                &mut stream,
                404,
                "Not Found",
                r#"{"error":"WebUI is disabled in MiD Settings"}"#,
            );
        }
        return;
    }

    // 2. Public health endpoint (so clients can verify connectivity & device name)
    if req.method == "GET" && (req.path == "/api/health" || req.path == "/health") {
        let body = json!({
            "ok": true,
            "app": "MiD",
            "version": env!("CARGO_PKG_VERSION"),
            "device": device_name,
            "vault": vault_name,
            "webui_enabled": webui_enabled,
            "auth_required": auth_req,
        })
        .to_string();
        write_json_response(&mut stream, 200, "OK", &body);
        return;
    }

    // 3. WebUI Authentication endpoints (`/api/auth/me`, `/api/auth/login`, `/api/auth/logout`)
    if req.method == "GET" && req.path == "/api/auth/me" {
        let authed = check_auth(&req, &token, &webui_password, &state.sessions);
        let body = json!({
            "authenticated": authed,
            "auth_required": auth_req,
            "username_required": username_req,
            "device": device_name,
            "vault": vault_name,
            "webui_enabled": webui_enabled,
        })
        .to_string();
        write_json_response(&mut stream, 200, "OK", &body);
        return;
    }

    if req.method == "POST" && req.path == "/api/auth/login" {
        let parsed: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
        let provided_user = parsed
            .get("username")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        let provided = parsed
            .get("password")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let expected_user = webui_username.trim();
        let user_ok = expected_user.is_empty() || provided_user == expected_user;
        let pass_ok = if !webui_password.is_empty() {
            provided == webui_password
        } else {
            provided == token.trim()
        };
        let valid = if !auth_req {
            true
        } else {
            user_ok && pass_ok
        };

        if !valid {
            let err_json = if username_req {
                r#"{"error":"Invalid username or password"}"#
            } else {
                r#"{"error":"Invalid password"}"#
            };
            write_json_response(&mut stream, 401, "Unauthorized", err_json);
            return;
        }

        let sid = format!("{}-{}", uuid::Uuid::new_v4(), uuid::Uuid::new_v4());
        if let Ok(mut guard) = state.sessions.lock() {
            guard.insert(sid.clone());
        }
        let cookie = format!(
            "Set-Cookie: mid_session={}; HttpOnly; SameSite=Lax; Path=/; Max-Age=2592000\r\n",
            sid
        );
        let body = json!({ "ok": true, "token": sid }).to_string();
        write_response_with_headers(
            &mut stream,
            200,
            "OK",
            "application/json; charset=utf-8",
            &cookie,
            &body,
        );
        return;
    }

    if req.method == "POST" && req.path == "/api/auth/logout" {
        if let Some(sid) = extract_cookie_session(&req) {
            if let Ok(mut guard) = state.sessions.lock() {
                guard.remove(&sid);
            }
        }
        let cookie = "Set-Cookie: mid_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0\r\n";
        write_response_with_headers(
            &mut stream,
            200,
            "OK",
            "application/json; charset=utf-8",
            cookie,
            r#"{"ok":true}"#,
        );
        return;
    }

    if !check_auth(&req, &token, &webui_password, &state.sessions) {
        write_json_response(
            &mut stream,
            401,
            "Unauthorized",
            r#"{"error":"Unauthorized: sign in or pass a valid Bearer token"}"#,
        );
        return;
    }

    // Streamable HTTP MCP JSON-RPC 2.0 endpoint
    if req.method == "POST" && req.path == "/mcp" {
        let Ok(rpc) = serde_json::from_str::<Value>(&req.body) else {
            write_json_response(
                &mut stream,
                400,
                "Bad Request",
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}"#,
            );
            return;
        };
        if let Some(resp) = handle_mcp_request(&vault_root, &rpc) {
            write_json_response(&mut stream, 200, "OK", &resp.to_string());
        } else {
            write_json_response(&mut stream, 202, "Accepted", "{}");
        }
        return;
    }

    let ws_state = load_workspace_state(&vault_root);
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

    let (status, reason, body) = match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/files") => {
            let mut args = serde_json::Map::new();
            if let Some(f) = req.query.get("folder") {
                args.insert("folder".into(), Value::String(f.clone()));
            }
            if let Some(p) = req.query.get("pattern") {
                args.insert("pattern".into(), Value::String(p.clone()));
            }
            if let Some(l) = req.query.get("limit").and_then(|s| s.parse::<u64>().ok()) {
                args.insert("limit".into(), Value::Number(l.into()));
            }
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "list_files",
                &Value::Object(args),
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("GET", "/api/tabs") => {
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "get_open_tabs",
                &json!({}),
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("GET", "/api/tags") => {
            let include_files = req
                .query
                .get("include_files")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let mut args = serde_json::Map::new();
            if include_files {
                args.insert("include_files".into(), Value::Bool(true));
            }
            if let Some(tag) = req.query.get("tag").filter(|s| !s.trim().is_empty()) {
                args.insert("tag".into(), Value::String(tag.clone()));
            }
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "list_tags",
                &Value::Object(args),
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("GET", "/api/search") => {
            let q = req.query.get("q").cloned().unwrap_or_default();
            let regex = req
                .query
                .get("regex")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let yaml_only = req
                .query
                .get("yaml_only")
                .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            let limit = req
                .query
                .get("limit")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(30);
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "search_vault",
                &json!({
                    "query": q,
                    "regex": regex,
                    "yaml_only": yaml_only,
                    "limit": limit,
                }),
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("GET", "/api/note") => {
            let rel = req.query.get("path").cloned().unwrap_or_default();
            let mut args = serde_json::Map::new();
            args.insert("rel_path".into(), Value::String(rel));
            if let Some(s) = req
                .query
                .get("start_line")
                .and_then(|v| v.parse::<u64>().ok())
            {
                args.insert("start_line".into(), Value::Number(s.into()));
            }
            if let Some(e) = req
                .query
                .get("end_line")
                .and_then(|v| v.parse::<u64>().ok())
            {
                args.insert("end_line".into(), Value::Number(e.into()));
            } else {
                // Full file read for remote editor/TUI
                args.insert("end_line".into(), Value::Number(100_000u64.into()));
            }
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "read_note",
                &Value::Object(args),
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("PUT", "/api/note") | ("POST", "/api/note") => {
            let args: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "write_note",
                &args,
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("PATCH", "/api/note") => {
            let args: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "edit_note",
                &args,
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("DELETE", "/api/note") => {
            let rel = req.query.get("path").cloned().unwrap_or_default();
            match safe_delete_note(&vault_root, &rel) {
                Ok(clean) => {
                    modified_files.push(clean.clone());
                    (200, "OK", json!({ "ok": true, "deleted": clean }).to_string())
                }
                Err(err) => (400, "Bad Request", json!({ "error": err }).to_string()),
            }
        }
        ("GET", "/api/todos") => {
            let mut args = serde_json::Map::new();
            args.insert("action".into(), Value::String("list".into()));
            if let Some(p) = req.query.get("path").filter(|s| !s.trim().is_empty()) {
                args.insert("path".into(), Value::String(p.clone()));
            }
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "manage_todos",
                &Value::Object(args),
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        ("POST", "/api/todos") => {
            let args: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
            let out = execute_native_tool(
                &vault_root,
                &todo_file,
                active_note.as_ref(),
                &ws_state.open_tabs,
                "manage_todos",
                &args,
                &mut modified_files,
                &mut todo_modified,
            );
            (200, "OK", out)
        }
        // --- AI Chat Endpoints (shared by WebUI & remote mid-cli/TUI, backed by `.mid/chats/*.jsonl`) ---
        ("GET", "/api/ai/sessions") => {
            let sessions: Vec<Value> = list_chat_sessions(&vault_root)
                .into_iter()
                .map(|s| {
                    json!({
                        "id": s.id,
                        "title": s.title,
                        "message_count": s.message_count,
                        "updated_ts": s.updated_ts,
                    })
                })
                .collect();
            let ai_cfg = state
                .ai_config
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            (
                200,
                "OK",
                json!({
                    "sessions": sessions,
                    "model": ai_cfg.model,
                    "configured": !ai_cfg.base_url.trim().is_empty(),
                })
                .to_string(),
            )
        }
        ("GET", "/api/ai/session") => {
            let sid = req.query.get("id").cloned().unwrap_or_default();
            let msgs = if sid.trim().is_empty() {
                Vec::new()
            } else {
                load_chat_session(&vault_root, &sid)
            };
            (
                200,
                "OK",
                json!({ "session_id": sid, "messages": msgs }).to_string(),
            )
        }
        ("DELETE", "/api/ai/session") => {
            let sid = req.query.get("id").cloned().unwrap_or_default();
            if !sid.trim().is_empty() {
                delete_chat_session(&vault_root, &sid);
            }
            (200, "OK", json!({ "ok": true, "deleted": sid }).to_string())
        }
        ("GET", "/api/ai/models") => {
            let ai_cfg = state
                .ai_config
                .lock()
                .map(|g| g.clone())
                .unwrap_or_default();
            match fetch_available_models(&ai_cfg) {
                Ok(models) => (
                    200,
                    "OK",
                    json!({ "models": models, "current": ai_cfg.model }).to_string(),
                ),
                Err(err) => (
                    200,
                    "OK",
                    json!({ "models": [], "current": ai_cfg.model, "error": err }).to_string(),
                ),
            }
        }
        ("POST", "/api/ai/chat") => {
            let body_json: Value = serde_json::from_str(&req.body).unwrap_or_else(|_| json!({}));
            let prompt = body_json
                .get("prompt")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if prompt.is_empty() {
                (400, "Bad Request", r#"{"error":"Prompt cannot be empty"}"#.to_string())
            } else {
                let sid = body_json
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(new_session_id);
                let mut ai_cfg = state
                    .ai_config
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                if let Some(m) = body_json
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                {
                    ai_cfg.model = m.to_string();
                }

                let history = load_chat_session(&vault_root, &sid);
                let user_msg = AiChatMessage {
                    ts: Local::now().timestamp(),
                    role: AiRole::User,
                    content: prompt.clone(),
                    tool_trace: Vec::new(),
                    device: device_name.clone(),
                };
                append_chat_message(&vault_root, &sid, &user_msg);

                match run_agent_turn(
                    &ai_cfg,
                    &vault_root,
                    &todo_file,
                    active_note.as_ref(),
                    &ws_state.open_tabs,
                    &history,
                    &prompt,
                    None,
                ) {
                    Ok(run) => {
                        let reply = if run.assistant_reply.is_empty() {
                            "(No text response)".to_string()
                        } else {
                            run.assistant_reply
                        };
                        let assistant_msg = AiChatMessage {
                            ts: Local::now().timestamp(),
                            role: AiRole::Assistant,
                            content: reply.clone(),
                            tool_trace: run.tool_trace.clone(),
                            device: device_name.clone(),
                        };
                        append_chat_message(&vault_root, &sid, &assistant_msg);
                        modified_files.extend(run.modified_files.clone());
                        modified_files.push(format!(".mid/chats/{}.jsonl", sid));
                        if run.todo_modified {
                            todo_modified = true;
                        }
                        let all_msgs = load_chat_session(&vault_root, &sid);
                        (
                            200,
                            "OK",
                            json!({
                                "ok": true,
                                "session_id": sid,
                                "reply": reply,
                                "tool_trace": run.tool_trace,
                                "modified_files": run.modified_files,
                                "messages": all_msgs,
                            })
                            .to_string(),
                        )
                    }
                    Err(err) => {
                        let err_msg = AiChatMessage {
                            ts: Local::now().timestamp(),
                            role: AiRole::Assistant,
                            content: format!("⚠ {}", err),
                            tool_trace: Vec::new(),
                            device: device_name.clone(),
                        };
                        append_chat_message(&vault_root, &sid, &err_msg);
                        (
                            200,
                            "OK",
                            json!({
                                "ok": false,
                                "session_id": sid,
                                "error": err,
                                "messages": load_chat_session(&vault_root, &sid),
                            })
                            .to_string(),
                        )
                    }
                }
            }
        }
        _ => (
            404,
            "Not Found",
            json!({ "error": format!("Unknown route: {} {}", req.method, req.path) }).to_string(),
        ),
    };

    state.record_changes(modified_files, todo_modified);
    write_json_response(&mut stream, status, reason, &body);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http_exchange(addr: &str, raw_req: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(raw_req.as_bytes()).unwrap();
        s.flush().unwrap();
        let mut buf = String::new();
        let _ = s.read_to_string(&mut buf);
        buf
    }

    #[test]
    fn http_server_serves_rest_api_auth_and_streamable_mcp() {
        let tmp = std::env::temp_dir().join(format!("mid_http_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("readme.md"), "# Remote Hello\nFrom HTTP API.\n").unwrap();

        let state = Arc::new(HttpServerState::new(
            tmp.clone(),
            "Win-Desktop".to_string(),
            "secret123".to_string(),
            true,
            "admin".to_string(),
            "webpass456".to_string(),
            AiConfig::default(),
        ));
        let handle = spawn_http_server("127.0.0.1:0", state.clone()).unwrap();
        let addr = handle.bind_addr.clone();

        // 0. WebUI served when enabled, 404 when disabled
        let web_on = http_exchange(&addr, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(web_on.contains("200 OK"));
        assert!(web_on.contains("MiD WebUI"));

        state.webui_enabled.store(false, Ordering::SeqCst);
        let web_off = http_exchange(&addr, "GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(web_off.contains("404 Not Found"));
        state.webui_enabled.store(true, Ordering::SeqCst);

        // 0b. WebUI login validates both username and password and issues session cookie
        let bad_user_body = r#"{"username":"wrong","password":"webpass456"}"#;
        let bad_user_login = http_exchange(
            &addr,
            &format!(
                "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                bad_user_body.len(),
                bad_user_body
            ),
        );
        assert!(bad_user_login.contains("401 Unauthorized"));

        let bad_body = r#"{"username":"admin","password":"wrong"}"#;
        let bad_login = http_exchange(
            &addr,
            &format!(
                "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                bad_body.len(),
                bad_body
            ),
        );
        assert!(bad_login.contains("401 Unauthorized"));

        let ok_body = r#"{"username":"admin","password":"webpass456"}"#;
        let ok_login = http_exchange(
            &addr,
            &format!(
                "POST /api/auth/login HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{}",
                ok_body.len(),
                ok_body
            ),
        );
        assert!(ok_login.contains("200 OK"));
        assert!(ok_login.contains("Set-Cookie: mid_session="));
        let cookie_val = ok_login
            .lines()
            .find_map(|l| l.strip_prefix("Set-Cookie: mid_session="))
            .and_then(|rest| rest.split(';').next())
            .unwrap()
            .to_string();

        // Cookie session authenticates standard /api/files endpoint (same API as TUI!)
        let cookie_files = http_exchange(
            &addr,
            &format!(
                "GET /api/files HTTP/1.1\r\nHost: localhost\r\nCookie: mid_session={}\r\n\r\n",
                cookie_val
            ),
        );
        assert!(cookie_files.contains("200 OK"));
        assert!(cookie_files.contains("readme.md"));

        // 1. Health endpoint works without auth
        let health = http_exchange(&addr, "GET /api/health HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(health.contains("200 OK"));
        assert!(health.contains("Win-Desktop"));

        // 2. Unauthorized without token
        let unauth = http_exchange(&addr, "GET /api/files HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(unauth.contains("401 Unauthorized"));

        // 3. Authorized GET /api/files + GET /api/note
        let files = http_exchange(
            &addr,
            "GET /api/files HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret123\r\n\r\n",
        );
        assert!(files.contains("readme.md"));

        // 4. PUT /api/note writes file and records change for GUI hot-reload
        let put_body = r##"{"rel_path":"remote.md","content":"# Created Remotely\n"}"##;
        let put_req = format!(
            "PUT /api/note HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret123\r\nContent-Length: {}\r\n\r\n{}",
            put_body.len(),
            put_body
        );
        let put_resp = http_exchange(&addr, &put_req);
        assert!(put_resp.contains("\"ok\":true"));
        assert!(tmp.join("remote.md").exists());
        let (changed, _) = state.drain_changes();
        assert_eq!(changed, vec!["remote.md"]);

        // 5. POST /mcp handles Streamable HTTP MCP tools/list
        let mcp_body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
        let mcp_req = format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret123\r\nContent-Length: {}\r\n\r\n{}",
            mcp_body.len(),
            mcp_body
        );
        let mcp_resp = http_exchange(&addr, &mcp_req);
        assert!(mcp_resp.contains("get_open_tabs"));

        // 6. GET /api/ai/sessions works with auth
        let ai_sess = http_exchange(
            &addr,
            "GET /api/ai/sessions HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret123\r\n\r\n",
        );
        assert!(ai_sess.contains("200 OK"));
        assert!(ai_sess.contains("\"sessions\""));

        handle.stop();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn generate_bearer_token_is_unique_and_urlsafe() {
        let a = generate_bearer_token();
        let b = generate_bearer_token();
        assert!(a.starts_with("mid_"));
        assert_eq!(a.len(), 36);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
        assert_ne!(a, b);
    }
}
