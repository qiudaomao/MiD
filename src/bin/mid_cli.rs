use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use mid_core::ai::{
    ActiveNoteSnapshot, AiChatMessage, AiRole, append_chat_message, execute_native_tool,
    list_chat_sessions, load_chat_session, load_workspace_state, new_session_id, run_agent_turn,
};
use mid_core::config::AppConfig;
use mid_core::http_server::run_http_server_blocking;
use mid_core::mcp::run_stdio_server;
use mid_core::todo::DEFAULT_TODO_FILENAME;
use mid_core::updater::{
    CURRENT_VERSION, UpdateCheck, check_for_update, download_and_install_update,
};
use mid_core::vault::Vault;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CliProfile {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    remote: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    password: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    vault: String,
}

/// CLI & TUI configuration persisted at `~/.config/mid/config.json` (override with `--config`).
/// Allows running `mid-cli` directly into TUI without passing `--remote` / `--token` every time.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CliConfig {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    default_profile: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    remote: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    password: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    vault: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    profiles: BTreeMap<String, CliProfile>,
}

impl CliConfig {
    /// Standard `~/.config/mid/config.json` path (honoring `$XDG_CONFIG_HOME` if set on Linux/macOS).
    fn default_path() -> PathBuf {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("mid").join("config.json");
            }
        }
        if let Some(home) = dirs::home_dir() {
            return home.join(".config").join("mid").join("config.json");
        }
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("mid")
            .join("config.json")
    }

    fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating {}: {}", parent.display(), e))?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(path, format!("{}\n", json))
            .map_err(|e| format!("Failed writing {}: {}", path.display(), e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// Resolve `(remote, auth_token_or_password, vault)` for the requested or default profile.
    fn resolve(&self, requested_profile: Option<&str>) -> (Option<String>, String, Option<PathBuf>) {
        let profile_name = requested_profile
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let d = self.default_profile.trim();
                if d.is_empty() { None } else { Some(d) }
            });

        let (rem, tok, pass, vlt) = if let Some(name) = profile_name {
            if let Some(p) = self.profiles.get(name) {
                (
                    p.remote.trim(),
                    p.token.trim(),
                    p.password.as_str(),
                    p.vault.trim(),
                )
            } else {
                (
                    self.remote.trim(),
                    self.token.trim(),
                    self.password.as_str(),
                    self.vault.trim(),
                )
            }
        } else {
            (
                self.remote.trim(),
                self.token.trim(),
                self.password.as_str(),
                self.vault.trim(),
            )
        };

        let remote_opt = if rem.is_empty() {
            None
        } else {
            Some(rem.to_string())
        };
        let auth = if !tok.is_empty() {
            tok.to_string()
        } else if !pass.is_empty() {
            pass.to_string()
        } else {
            String::new()
        };
        let vault_opt = if vlt.is_empty() {
            None
        } else {
            Some(PathBuf::from(vlt))
        };
        (remote_opt, auth, vault_opt)
    }
}

enum Backend {
    Local { vault_root: PathBuf },
    Remote { base_url: String, token: String },
}

impl Backend {
    fn label(&self) -> String {
        match self {
            Backend::Local { vault_root } => format!("LOCAL {}", vault_root.display()),
            Backend::Remote { base_url, .. } => format!("REMOTE {}", base_url),
        }
    }

    fn remote_request(
        base_url: &str,
        token: &str,
        method: &str,
        path_and_query: &str,
        json_body: Option<&Value>,
    ) -> Result<Value, String> {
        let url = format!("{}{}", base_url.trim_end_matches('/'), path_and_query);
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "--connect-timeout",
            "10",
            "--max-time",
            "120",
            "-X",
            method,
            "-H",
            "Accept: application/json",
        ]);
        if !token.trim().is_empty() {
            cmd.arg("-H")
                .arg(format!("Authorization: Bearer {}", token.trim()));
        }

        let mut tmp_file: Option<PathBuf> = None;
        if let Some(body) = json_body {
            let tmp = std::env::temp_dir().join(format!(
                "mid_cli_req_{}.json",
                uuid::Uuid::new_v4()
            ));
            let s = serde_json::to_string(body).map_err(|e| e.to_string())?;
            fs::write(&tmp, s).map_err(|e| e.to_string())?;
            cmd.args([
                "-H",
                "Content-Type: application/json",
                "--data-binary",
                &format!("@{}", tmp.display()),
            ]);
            tmp_file = Some(tmp);
        }
        cmd.arg(&url);

        let output = cmd.output();
        if let Some(tmp) = tmp_file {
            let _ = fs::remove_file(tmp);
        }

        let output = output.map_err(|e| format!("Failed invoking curl: {}", e))?;
        if !output.status.success() {
            return Err(format!(
                "HTTP request failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let val: Value = serde_json::from_str(&stdout).map_err(|e| {
            let preview: String = stdout.chars().take(180).collect();
            format!("Invalid JSON from server ({}): {}", e, preview)
        })?;
        if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
            return Err(err.to_string());
        }
        Ok(val)
    }

    fn local_tool(vault_root: &Path, name: &str, args: &Value) -> Result<Value, String> {
        let ws = load_workspace_state(vault_root);
        let active_note = ws.active_tab.as_ref().and_then(|rel| {
            let content = fs::read_to_string(vault_root.join(rel)).ok()?;
            Some(ActiveNoteSnapshot {
                rel_path: rel.clone(),
                content,
            })
        });
        let todo_file = ws
            .active_todo_rel
            .as_ref()
            .map(|r| vault_root.join(r))
            .unwrap_or_else(|| vault_root.join(DEFAULT_TODO_FILENAME));
        let mut modified = Vec::new();
        let mut todo_mod = false;
        let out = execute_native_tool(
            vault_root,
            &todo_file,
            active_note.as_ref(),
            &ws.open_tabs,
            name,
            args,
            &mut modified,
            &mut todo_mod,
        );
        let val: Value = serde_json::from_str(&out).map_err(|e| e.to_string())?;
        if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
            return Err(err.to_string());
        }
        Ok(val)
    }

    fn health(&self) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => Ok(json!({
                "ok": true,
                "mode": "local",
                "vault": vault_root.display().to_string(),
                "device": AppConfig::load().effective_device_name(),
            })),
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "GET", "/api/health", None)
            }
        }
    }

    fn list_files(&self, pattern: Option<&str>, limit: usize) -> Result<Vec<String>, String> {
        let val = match self {
            Backend::Local { vault_root } => {
                let mut args = json!({ "limit": limit });
                if let Some(p) = pattern {
                    args["pattern"] = Value::String(p.to_string());
                }
                Self::local_tool(vault_root, "list_files", &args)?
            }
            Backend::Remote { base_url, token } => {
                let mut qs = format!("/api/files?limit={}", limit);
                if let Some(p) = pattern {
                    qs.push_str(&format!("&pattern={}", url_encode(p)));
                }
                Self::remote_request(base_url, token, "GET", &qs, None)?
            }
        };
        Ok(val["files"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect())
    }

    fn open_tabs(&self) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => {
                Self::local_tool(vault_root, "get_open_tabs", &json!({}))
            }
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "GET", "/api/tabs", None)
            }
        }
    }

    fn list_tags(&self) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => Self::local_tool(vault_root, "list_tags", &json!({})),
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "GET", "/api/tags", None)
            }
        }
    }

    fn search(&self, query: &str, regex: bool, yaml_only: bool) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => Self::local_tool(
                vault_root,
                "search_vault",
                &json!({ "query": query, "regex": regex, "yaml_only": yaml_only, "limit": 40 }),
            ),
            Backend::Remote { base_url, token } => {
                let path = format!(
                    "/api/search?q={}&regex={}&yaml_only={}&limit=40",
                    url_encode(query),
                    regex,
                    yaml_only
                );
                Self::remote_request(base_url, token, "GET", &path, None)
            }
        }
    }

    fn read_note(&self, rel_path: &str) -> Result<String, String> {
        let val = match self {
            Backend::Local { vault_root } => Self::local_tool(
                vault_root,
                "read_note",
                &json!({ "rel_path": rel_path, "start_line": 1, "end_line": 100000 }),
            )?,
            Backend::Remote { base_url, token } => {
                let path = format!("/api/note?path={}", url_encode(rel_path));
                Self::remote_request(base_url, token, "GET", &path, None)?
            }
        };
        Ok(val["content"].as_str().unwrap_or("").to_string())
    }

    fn write_note(&self, rel_path: &str, content: &str) -> Result<Value, String> {
        let body = json!({ "rel_path": rel_path, "content": content });
        match self {
            Backend::Local { vault_root } => Self::local_tool(vault_root, "write_note", &body),
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "PUT", "/api/note", Some(&body))
            }
        }
    }

    fn edit_note(&self, rel_path: &str, old_text: &str, new_text: &str) -> Result<Value, String> {
        let body = json!({ "rel_path": rel_path, "old_text": old_text, "new_text": new_text });
        match self {
            Backend::Local { vault_root } => Self::local_tool(vault_root, "edit_note", &body),
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "PATCH", "/api/note", Some(&body))
            }
        }
    }

    fn delete_note(&self, rel_path: &str) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => {
                let clean = rel_path.trim().replace('\\', "/").trim_start_matches('/').to_string();
                for c in Path::new(&clean).components() {
                    if !matches!(c, Component::Normal(_)) {
                        return Err(format!("Invalid path: {}", rel_path));
                    }
                }
                fs::remove_file(vault_root.join(&clean)).map_err(|e| e.to_string())?;
                Ok(json!({ "ok": true, "deleted": clean }))
            }
            Backend::Remote { base_url, token } => {
                let path = format!("/api/note?path={}", url_encode(rel_path));
                Self::remote_request(base_url, token, "DELETE", &path, None)
            }
        }
    }

    fn todos_list(&self) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => {
                Self::local_tool(vault_root, "manage_todos", &json!({ "action": "list" }))
            }
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "GET", "/api/todos", None)
            }
        }
    }

    fn todos_action(&self, payload: &Value) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => Self::local_tool(vault_root, "manage_todos", payload),
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "POST", "/api/todos", Some(payload))
            }
        }
    }

    fn ai_sessions(&self) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => {
                let mut cfg = AppConfig::load();
                cfg.load_vault_settings(vault_root);
                let sessions: Vec<Value> = list_chat_sessions(vault_root)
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
                Ok(json!({ "sessions": sessions, "model": cfg.ai.model }))
            }
            Backend::Remote { base_url, token } => {
                Self::remote_request(base_url, token, "GET", "/api/ai/sessions", None)
            }
        }
    }

    fn ai_load_session(&self, sid: &str) -> Result<Vec<AiChatMessage>, String> {
        match self {
            Backend::Local { vault_root } => Ok(load_chat_session(vault_root, sid)),
            Backend::Remote { base_url, token } => {
                let path = format!("/api/ai/session?id={}", url_encode(sid));
                let val = Self::remote_request(base_url, token, "GET", &path, None)?;
                let msgs: Vec<AiChatMessage> =
                    serde_json::from_value(val["messages"].clone()).unwrap_or_default();
                Ok(msgs)
            }
        }
    }

    fn ai_chat(
        &self,
        session_id: Option<&str>,
        prompt: &str,
        model: Option<&str>,
    ) -> Result<Value, String> {
        match self {
            Backend::Local { vault_root } => {
                let mut cfg = AppConfig::load();
                cfg.load_vault_settings(vault_root);
                if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                    cfg.ai.model = m.trim().to_string();
                }
                let sid = session_id
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(new_session_id);
                let ws = load_workspace_state(vault_root);
                let active_note = ws.active_tab.as_ref().and_then(|rel| {
                    let content = fs::read_to_string(vault_root.join(rel)).ok()?;
                    Some(ActiveNoteSnapshot {
                        rel_path: rel.clone(),
                        content,
                    })
                });
                let todo_file = ws
                    .active_todo_rel
                    .as_ref()
                    .map(|r| vault_root.join(r))
                    .unwrap_or_else(|| vault_root.join(DEFAULT_TODO_FILENAME));
                let history = load_chat_session(vault_root, &sid);
                let dev = cfg.effective_device_name();
                append_chat_message(
                    vault_root,
                    &sid,
                    &AiChatMessage {
                        ts: chrono::Local::now().timestamp(),
                        role: AiRole::User,
                        content: prompt.to_string(),
                        tool_trace: Vec::new(),
                        device: dev.clone(),
                    },
                );
                let run = run_agent_turn(
                    &cfg.ai,
                    vault_root,
                    &todo_file,
                    active_note.as_ref(),
                    &ws.open_tabs,
                    &history,
                    prompt,
                    None,
                )?;
                let reply = if run.assistant_reply.is_empty() {
                    "(No text response)".to_string()
                } else {
                    run.assistant_reply
                };
                append_chat_message(
                    vault_root,
                    &sid,
                    &AiChatMessage {
                        ts: chrono::Local::now().timestamp(),
                        role: AiRole::Assistant,
                        content: reply.clone(),
                        tool_trace: run.tool_trace.clone(),
                        device: dev,
                    },
                );
                let messages = load_chat_session(vault_root, &sid);
                Ok(json!({
                    "ok": true,
                    "session_id": sid,
                    "reply": reply,
                    "tool_trace": run.tool_trace,
                    "modified_files": run.modified_files,
                    "messages": messages,
                }))
            }
            Backend::Remote { base_url, token } => {
                let mut body = json!({ "prompt": prompt });
                if let Some(sid) = session_id.filter(|s| !s.trim().is_empty()) {
                    body["session_id"] = Value::String(sid.to_string());
                }
                if let Some(m) = model.filter(|s| !s.trim().is_empty()) {
                    body["model"] = Value::String(m.to_string());
                }
                Self::remote_request(base_url, token, "POST", "/api/ai/chat", Some(&body))
            }
        }
    }
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for b in input.as_bytes() {
        let ok = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/');
        if ok {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn print_help() {
    println!(
        r#"mid-cli — Standalone MiD CLI, TUI & Headless HTTP/MCP Server

USAGE:
  mid-cli [GLOBAL OPTIONS] [COMMAND]

CONFIG FILE:
  ~/.config/mid/config.json  (auto-loaded so `mid-cli` opens TUI directly!)

GLOBAL OPTIONS:
  -p, --profile <NAME> Select a named profile from ~/.config/mid/config.json (or $MID_PROFILE)
  --config <PATH>      Use a custom CLI config file path
  --remote <URL>       Connect remotely to a MiD GUI or `mid-cli serve` (or $MID_REMOTE)
                       Example: --remote http://192.168.1.20:3927
  --token <TOKEN>      Bearer token for remote HTTP auth (or $MID_TOKEN)
  --password <PASS>    WebUI/HTTP password (also accepted as auth, or $MID_PASSWORD)
  --vault <PATH>       Local vault path (defaults to config.json or last opened MiD vault)
  -h, --help           Show this help message

COMMANDS:
  tui                  Launch interactive split-pane Terminal UI (default if no command given)
  config path          Print config file path (~/.config/mid/config.json)
  config show          Show current ~/.config/mid/config.json
  config init          Create a starter ~/.config/mid/config.json template
  config set           Save --remote / --token / --password / --vault (add -p <name> for a profile)
  config use <NAME>    Switch default_profile in ~/.config/mid/config.json
  serve                Start headless HTTP + WebUI + Streamable MCP server
                       Options: --bind 0.0.0.0:3927 --token <TOKEN> --username <USER> --password <PASS> [--no-webui]
  mcp                  Start headless stdio MCP (Model Context Protocol) server
  health               Check connection, device name, and vault status
  ls [pattern]         List notes (supports wildcards like '*.todo.md')
  tabs                 List currently open tabs in MiD GUI
  tags                 List tags and note counts
  search <query>       Full-text vault search (options: --regex, --yaml)
  read <rel_path>      Print note content
  write <rel_path> [content|-]
                       Create or overwrite a note (reads stdin if '-' or piped)
  edit <rel_path> --old <OLD> --new <NEW>
                       Targeted text replacement in a note
  rm <rel_path>        Delete a note
  todos                List todos
  todos add <title>    Add a new todo item
  todos toggle <id|title>
                       Toggle completion of a todo item
  chat <prompt>        Ask AI assistant (with native vault tools & .mid/chats/*.jsonl history)
                       Options: --session <ID> --model <MODEL>
  update [--check]     Check or install latest MiD release (zero GitHub API quota!)
  -V, --version        Print current version

EXAMPLES:
  # Save Windows GUI remote once into ~/.config/mid/config.json, then just run `mid-cli`:
  mid-cli config set --remote http://192.168.1.20:3927 --password mypass -p win
  mid-cli

  # Switch profile on the fly:
  mid-cli -p mbp

  # Start a headless HTTP + WebUI + MCP server on Linux:
  mid-cli serve --bind 0.0.0.0:3927 --vault ~/notes --password mypass
"#
    );
}

fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return;
    }
    if raw_args.iter().any(|a| a == "-V" || a == "--version") {
        println!("mid-cli {}", CURRENT_VERSION);
        return;
    }

    let mut config_path_arg: Option<PathBuf> = None;
    let mut profile_arg = std::env::var("MID_PROFILE")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut remote_cli: Option<String> = None;
    let mut token_cli: Option<String> = None;
    let mut username_cli: Option<String> = None;
    let mut password_cli: Option<String> = None;
    let mut webui_override: Option<bool> = None;
    let mut vault_cli: Option<PathBuf> = None;
    let mut bind_arg: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < raw_args.len() {
        match raw_args[i].as_str() {
            "--config" if i + 1 < raw_args.len() => {
                config_path_arg = Some(PathBuf::from(&raw_args[i + 1]));
                i += 2;
            }
            "--profile" | "-p" if i + 1 < raw_args.len() => {
                profile_arg = Some(raw_args[i + 1].clone());
                i += 2;
            }
            "--remote" if i + 1 < raw_args.len() => {
                remote_cli = Some(raw_args[i + 1].clone());
                i += 2;
            }
            "--token" if i + 1 < raw_args.len() => {
                token_cli = Some(raw_args[i + 1].clone());
                i += 2;
            }
            "--username" if i + 1 < raw_args.len() => {
                username_cli = Some(raw_args[i + 1].clone());
                i += 2;
            }
            "--password" if i + 1 < raw_args.len() => {
                password_cli = Some(raw_args[i + 1].clone());
                i += 2;
            }
            "--webui" => {
                webui_override = Some(true);
                i += 1;
            }
            "--no-webui" => {
                webui_override = Some(false);
                i += 1;
            }
            "--vault" if i + 1 < raw_args.len() => {
                vault_cli = Some(PathBuf::from(&raw_args[i + 1]));
                i += 2;
            }
            "--bind" if i + 1 < raw_args.len() => {
                bind_arg = Some(raw_args[i + 1].clone());
                i += 2;
            }
            other => {
                positional.push(other.to_string());
                i += 1;
            }
        }
    }

    let cli_cfg_path = config_path_arg.unwrap_or_else(CliConfig::default_path);
    let mut cli_cfg = CliConfig::load_from(&cli_cfg_path);
    let subcmd = positional.first().map(|s| s.as_str()).unwrap_or("tui");

    // `mid-cli config <path|show|init|set|use>`
    if subcmd == "config" {
        let action = positional.get(1).map(|s| s.as_str()).unwrap_or("show");
        let res: Result<(), String> = match action {
            "path" => {
                println!("{}", cli_cfg_path.display());
                Ok(())
            }
            "show" => {
                if !cli_cfg_path.exists() {
                    println!(
                        "# {} does not exist yet (run `mid-cli config init` or `mid-cli config set --remote ...`)",
                        cli_cfg_path.display()
                    );
                }
                println!("{}", serde_json::to_string_pretty(&cli_cfg).unwrap());
                Ok(())
            }
            "init" => {
                if cli_cfg_path.exists() {
                    println!("Config already exists at {}", cli_cfg_path.display());
                    Ok(())
                } else {
                    let mut starter = CliConfig {
                        default_profile: "default".to_string(),
                        remote: String::new(),
                        token: String::new(),
                        password: String::new(),
                        vault: String::new(),
                        profiles: BTreeMap::new(),
                    };
                    starter.profiles.insert(
                        "default".to_string(),
                        CliProfile {
                            remote: "http://127.0.0.1:3927".to_string(),
                            token: String::new(),
                            password: String::new(),
                            vault: String::new(),
                        },
                    );
                    starter
                        .save_to(&cli_cfg_path)
                        .map(|()| println!("Created {}", cli_cfg_path.display()))
                }
            }
            "set" => {
                if let Some(ref prof_name) = profile_arg {
                    let entry = cli_cfg.profiles.entry(prof_name.clone()).or_default();
                    if let Some(r) = remote_cli {
                        entry.remote = r;
                    }
                    if let Some(t) = token_cli {
                        entry.token = t;
                    }
                    if let Some(p) = password_cli {
                        entry.password = p;
                    }
                    if let Some(v) = vault_cli {
                        entry.vault = v.display().to_string();
                    }
                    cli_cfg.default_profile = prof_name.clone();
                } else {
                    if let Some(r) = remote_cli {
                        cli_cfg.remote = r;
                    }
                    if let Some(t) = token_cli {
                        cli_cfg.token = t;
                    }
                    if let Some(p) = password_cli {
                        cli_cfg.password = p;
                    }
                    if let Some(v) = vault_cli {
                        cli_cfg.vault = v.display().to_string();
                    }
                }
                cli_cfg
                    .save_to(&cli_cfg_path)
                    .map(|()| println!("Saved {}", cli_cfg_path.display()))
            }
            "use" => {
                let target = positional.get(2).map(|s| s.as_str()).unwrap_or("");
                if target.is_empty() {
                    Err("Usage: mid-cli config use <profile_name>".to_string())
                } else if !cli_cfg.profiles.contains_key(target) {
                    Err(format!(
                        "Profile '{}' not found in {}",
                        target,
                        cli_cfg_path.display()
                    ))
                } else {
                    cli_cfg.default_profile = target.to_string();
                    cli_cfg
                        .save_to(&cli_cfg_path)
                        .map(|()| println!("Default profile switched to '{}'", target))
                }
            }
            other => Err(format!(
                "Unknown config action '{}'. Use: path | show | init | set | use",
                other
            )),
        };
        if let Err(err) = res {
            eprintln!("Error: {}", err);
            std::process::exit(1);
        }
        return;
    }

    // Merge priority: CLI flags > Env vars > ~/.config/mid/config.json > GUI AppConfig
    let (cfg_remote, cfg_auth, cfg_vault) = cli_cfg.resolve(profile_arg.as_deref());
    let env_remote = std::env::var("MID_REMOTE")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let env_token = std::env::var("MID_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let env_username = std::env::var("MID_USERNAME")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let env_password = std::env::var("MID_PASSWORD")
        .ok()
        .filter(|s| !s.is_empty());

    let remote = remote_cli.or(env_remote).or(cfg_remote);
    let token = token_cli
        .or(env_token)
        .or_else(|| password_cli.clone())
        .or_else(|| env_password.clone())
        .unwrap_or(cfg_auth);
    let username_arg = username_cli.or(env_username);
    let password_arg = password_cli.or(env_password);

    let mut cfg = AppConfig::load();
    let local_vault = vault_cli
        .or(cfg_vault)
        .or_else(|| cfg.last_vault.clone())
        .filter(|p| p.exists() && p.is_dir())
        .unwrap_or_else(Vault::default_starter_vault);
    cfg.load_vault_settings(&local_vault);

    // Server subcommands always run locally against `local_vault`
    match subcmd {
        "serve" => {
            let bind = bind_arg.unwrap_or_else(|| {
                if cfg.http.bind.trim().is_empty() {
                    "0.0.0.0:3927".to_string()
                } else {
                    cfg.http.bind.clone()
                }
            });
            let tok = if token.is_empty() {
                cfg.http.token.clone()
            } else {
                token
            };
            let webui_on = webui_override.unwrap_or(cfg.http.webui_enabled);
            let webui_user = username_arg.unwrap_or_else(|| cfg.http.webui_username.clone());
            let webui_pass = password_arg.unwrap_or_else(|| cfg.http.webui_password.clone());
            if let Err(err) = run_http_server_blocking(
                &bind,
                local_vault,
                cfg.effective_device_name(),
                tok,
                webui_on,
                webui_user,
                webui_pass,
                cfg.ai.clone(),
            ) {
                eprintln!("Error: {}", err);
                std::process::exit(1);
            }
            return;
        }
        "mcp" => {
            run_stdio_server(&local_vault);
            return;
        }
        "update" => {
            let check_only = raw_args.iter().any(|a| a == "--check");
            match check_for_update() {
                Ok(UpdateCheck::UpToDate { current }) => {
                    println!("mid-cli v{} is already up to date.", current);
                }
                Ok(UpdateCheck::Available {
                    current,
                    latest,
                    download_url,
                }) => {
                    if check_only {
                        println!(
                            "Update available: v{} -> {}\nDownload: {}",
                            current, latest, download_url
                        );
                    } else {
                        println!("Updating mid-cli v{} -> {} ...", current, latest);
                        match download_and_install_update(&latest, false) {
                            Ok(info) => {
                                println!(
                                    "Successfully updated to {} ({})",
                                    info.version,
                                    info.target_path.display()
                                );
                            }
                            Err(err) => {
                                eprintln!("Update failed: {}", err);
                                std::process::exit(1);
                            }
                        }
                    }
                }
                Err(err) => {
                    eprintln!("Update check error: {}", err);
                    std::process::exit(1);
                }
            }
            return;
        }
        _ => {}
    }

    let backend = if let Some(url) = remote {
        Backend::Remote {
            base_url: url,
            token,
        }
    } else {
        Backend::Local {
            vault_root: local_vault,
        }
    };

    let result: Result<(), String> = match subcmd {
        "tui" => run_tui(&backend),
        "health" => {
            let v = backend.health();
            match v {
                Ok(val) => {
                    println!("{}", serde_json::to_string_pretty(&val).unwrap());
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        "ls" => {
            let pat = positional.get(1).map(|s| s.as_str());
            backend.list_files(pat, 300).map(|files| {
                for f in files {
                    println!("{}", f);
                }
            })
        }
        "tabs" => backend.open_tabs().map(|v| {
            println!("{}", serde_json::to_string_pretty(&v).unwrap());
        }),
        "tags" => backend.list_tags().map(|v| {
            if let Some(arr) = v["tags"].as_array() {
                for item in arr {
                    println!(
                        "#{:<24} {}",
                        item["tag"].as_str().unwrap_or(""),
                        item["count"].as_u64().unwrap_or(0)
                    );
                }
            }
        }),
        "search" => {
            let query = positional.get(1).map(|s| s.as_str()).unwrap_or("");
            if query.is_empty() {
                Err("Usage: mid-cli search <query> [--regex] [--yaml]".to_string())
            } else {
                let regex = positional.iter().any(|a| a == "--regex");
                let yaml = positional.iter().any(|a| a == "--yaml");
                backend.search(query, regex, yaml).map(|v| {
                    if let Some(hits) = v["hits"].as_array() {
                        for h in hits {
                            let rel = h["rel_path"].as_str().unwrap_or("");
                            if let Some(matches) = h["matches"].as_array() {
                                for m in matches {
                                    println!(
                                        "{}:{}: {}",
                                        rel,
                                        m["line"].as_u64().unwrap_or(1),
                                        m["text"].as_str().unwrap_or("")
                                    );
                                }
                            }
                        }
                    }
                })
            }
        }
        "read" => {
            let rel = positional.get(1).map(|s| s.as_str()).unwrap_or("");
            if rel.is_empty() {
                Err("Usage: mid-cli read <rel_path>".to_string())
            } else {
                backend.read_note(rel).map(|c| print!("{}", c))
            }
        }
        "write" => {
            let rel = positional.get(1).map(|s| s.as_str()).unwrap_or("");
            if rel.is_empty() {
                Err("Usage: mid-cli write <rel_path> [content|-]".to_string())
            } else {
                let content = match positional.get(2).map(|s| s.as_str()) {
                    Some("-") | None => {
                        let mut buf = String::new();
                        let _ = io::stdin().read_to_string(&mut buf);
                        buf
                    }
                    Some(text) => text.to_string(),
                };
                backend.write_note(rel, &content).map(|v| {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                })
            }
        }
        "edit" => {
            let rel = positional.get(1).map(|s| s.as_str()).unwrap_or("");
            let old = positional
                .windows(2)
                .find(|w| w[0] == "--old")
                .map(|w| w[1].as_str());
            let new = positional
                .windows(2)
                .find(|w| w[0] == "--new")
                .map(|w| w[1].as_str());
            match (rel.is_empty(), old, new) {
                (false, Some(o), Some(n)) => backend.edit_note(rel, o, n).map(|v| {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                }),
                _ => Err("Usage: mid-cli edit <rel_path> --old <OLD> --new <NEW>".to_string()),
            }
        }
        "rm" => {
            let rel = positional.get(1).map(|s| s.as_str()).unwrap_or("");
            if rel.is_empty() {
                Err("Usage: mid-cli rm <rel_path>".to_string())
            } else {
                backend.delete_note(rel).map(|v| {
                    println!("{}", serde_json::to_string_pretty(&v).unwrap());
                })
            }
        }
        "todos" => match positional.get(1).map(|s| s.as_str()) {
            None | Some("list") => backend.todos_list().map(|v| {
                if let Some(items) = v["items"].as_array() {
                    for it in items {
                        let done = if it["done"].as_bool().unwrap_or(false) {
                            "[x]"
                        } else {
                            "[ ]"
                        };
                        println!(
                            "{} {}  ({})",
                            done,
                            it["title"].as_str().unwrap_or(""),
                            it["id"].as_str().unwrap_or("")
                        );
                    }
                }
            }),
            Some("add") => {
                let title = positional[2..].join(" ");
                if title.trim().is_empty() {
                    Err("Usage: mid-cli todos add <title>".to_string())
                } else {
                    backend
                        .todos_action(&json!({ "action": "add", "title": title }))
                        .map(|v| println!("{}", serde_json::to_string_pretty(&v).unwrap()))
                }
            }
            Some("toggle") => {
                let target = positional[2..].join(" ");
                if target.trim().is_empty() {
                    Err("Usage: mid-cli todos toggle <id|title>".to_string())
                } else {
                    backend
                        .todos_action(&json!({ "action": "toggle", "title": target }))
                        .map(|v| println!("{}", serde_json::to_string_pretty(&v).unwrap()))
                }
            }
            Some(other) => Err(format!("Unknown todos subcommand: {}", other)),
        },
        "chat" => {
            let mut sid: Option<String> = None;
            let mut model: Option<String> = None;
            let mut prompt_parts: Vec<String> = Vec::new();
            let mut k = 1usize;
            while k < positional.len() {
                match positional[k].as_str() {
                    "--session" if k + 1 < positional.len() => {
                        sid = Some(positional[k + 1].clone());
                        k += 2;
                    }
                    "--model" if k + 1 < positional.len() => {
                        model = Some(positional[k + 1].clone());
                        k += 2;
                    }
                    other => {
                        prompt_parts.push(other.to_string());
                        k += 1;
                    }
                }
            }
            let prompt = prompt_parts.join(" ");
            if prompt.trim().is_empty() {
                Err("Usage: mid-cli chat <prompt> [--session <id>] [--model <model>]".to_string())
            } else {
                backend
                    .ai_chat(sid.as_deref(), &prompt, model.as_deref())
                    .map(|v| {
                        if let Some(tools) = v["tool_trace"].as_array() {
                            if !tools.is_empty() {
                                eprintln!(
                                    "[AI tools ({})]: {}",
                                    tools.len(),
                                    tools
                                        .iter()
                                        .filter_map(|t| t.as_str())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                );
                            }
                        }
                        if let Some(s) = v["session_id"].as_str() {
                            eprintln!("[session: {}]", s);
                        }
                        println!("{}", v["reply"].as_str().unwrap_or(""));
                    })
            }
        }
        other => Err(format!(
            "Unknown command '{}'. Run `mid-cli --help` for usage.",
            other
        )),
    };

    if let Err(err) = result {
        eprintln!("Error: {}", err);
        std::process::exit(1);
    }
}

// =============================================================================
// Interactive Terminal UI (TUI) — works identically on Local & Remote HTTP!
// =============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarMode {
    Files,
    Tabs,
    Search,
    Todos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Browse,
    Edit,
    SearchInput,
    NewNoteInput,
    NewTodoInput,
    AiChatInput,
}

#[derive(Clone)]
struct TodoRow {
    id: String,
    title: String,
    done: bool,
}

struct TuiApp {
    connection_title: String,
    sidebar_mode: SidebarMode,
    input_mode: InputMode,
    files: Vec<String>,
    open_tabs: Vec<String>,
    search_results: Vec<(String, usize, String)>,
    todos: Vec<TodoRow>,
    list_state: ListState,
    active_note: Option<String>,
    lines: Vec<String>,
    cursor_row: usize,
    cursor_col: usize,
    scroll_y: u16,
    dirty: bool,
    // Interactive AI Chat panel (`c` to toggle!)
    ai_open: bool,
    ai_session_id: String,
    ai_sessions: Vec<(String, String)>,
    ai_messages: Vec<AiChatMessage>,
    ai_model: String,
    ai_show_tools: bool,
    ai_scroll_y: u16,
    update_banner: Option<String>,
    update_rx: Option<std::sync::mpsc::Receiver<String>>,
    prompt_buf: String,
    status_msg: String,
}

impl TuiApp {
    fn new(backend: &Backend) -> Result<Self, String> {
        let health = backend.health()?;
        let dev = health["device"].as_str().unwrap_or("MiD");
        let vault = health["vault"].as_str().unwrap_or("");
        let connection_title = format!("{} · {} ({})", backend.label(), dev, vault);
        let files = backend.list_files(None, 300)?;
        let mut list_state = ListState::default();
        if !files.is_empty() {
            list_state.select(Some(0));
        }

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(UpdateCheck::Available { latest, .. }) = check_for_update() {
                let _ = tx.send(latest);
            }
        });

        let mut app = Self {
            connection_title,
            sidebar_mode: SidebarMode::Files,
            input_mode: InputMode::Browse,
            files,
            open_tabs: Vec::new(),
            search_results: Vec::new(),
            todos: Vec::new(),
            list_state,
            active_note: None,
            lines: vec![String::new()],
            cursor_row: 0,
            cursor_col: 0,
            scroll_y: 0,
            dirty: false,
            ai_open: false,
            ai_session_id: String::new(),
            ai_sessions: Vec::new(),
            ai_messages: Vec::new(),
            ai_model: String::new(),
            ai_show_tools: false,
            ai_scroll_y: 0,
            update_banner: None,
            update_rx: Some(rx),
            prompt_buf: String::new(),
            status_msg: "Ready — j/k move, Enter open, e edit, c AI chat, / search, t tabs, T todos, q quit"
                .to_string(),
        };
        app.refresh_tabs_and_todos(backend);
        if let Some(first) = app.files.first().cloned() {
            app.open_note(backend, &first);
        }
        Ok(app)
    }

    fn refresh_all(&mut self, backend: &Backend) {
        if let Ok(files) = backend.list_files(None, 300) {
            self.files = files;
        }
        self.refresh_tabs_and_todos(backend);
        if self.ai_open {
            self.refresh_ai(backend);
        }
        if let Some(cur) = self.active_note.clone() {
            if !self.dirty {
                self.open_note(backend, &cur);
            }
        }
        self.clamp_selection();
        self.status_msg = format!("Refreshed ({} files)", self.files.len());
    }

    fn refresh_ai(&mut self, backend: &Backend) {
        if let Ok(v) = backend.ai_sessions() {
            self.ai_model = v["model"].as_str().unwrap_or("").to_string();
            self.ai_sessions = v["sessions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|s| {
                    (
                        s["id"].as_str().unwrap_or("").to_string(),
                        s["title"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect();
            if self.ai_session_id.is_empty() {
                if let Some((first_id, _)) = self.ai_sessions.first().cloned() {
                    self.ai_session_id = first_id;
                }
            }
            if !self.ai_session_id.is_empty() {
                if let Ok(msgs) = backend.ai_load_session(&self.ai_session_id) {
                    self.ai_messages = msgs;
                }
            }
        }
    }

    fn refresh_tabs_and_todos(&mut self, backend: &Backend) {
        if let Ok(v) = backend.open_tabs() {
            self.open_tabs = v["tabs"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|t| t["rel_path"].as_str().map(|s| s.to_string()))
                .collect();
        }
        if let Ok(v) = backend.todos_list() {
            self.todos = v["items"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|t| TodoRow {
                    id: t["id"].as_str().unwrap_or("").to_string(),
                    title: t["title"].as_str().unwrap_or("").to_string(),
                    done: t["done"].as_bool().unwrap_or(false),
                })
                .collect();
        }
    }

    fn current_list_len(&self) -> usize {
        match self.sidebar_mode {
            SidebarMode::Files => self.files.len(),
            SidebarMode::Tabs => self.open_tabs.len(),
            SidebarMode::Search => self.search_results.len(),
            SidebarMode::Todos => self.todos.len(),
        }
    }

    fn clamp_selection(&mut self) {
        let len = self.current_list_len();
        if len == 0 {
            self.list_state.select(None);
        } else {
            let cur = self.list_state.selected().unwrap_or(0).min(len - 1);
            self.list_state.select(Some(cur));
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.current_list_len();
        if len == 0 {
            return;
        }
        let cur = self.list_state.selected().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, len as isize - 1) as usize;
        self.list_state.select(Some(next));
    }

    fn open_note(&mut self, backend: &Backend, rel_path: &str) {
        match backend.read_note(rel_path) {
            Ok(content) => {
                self.active_note = Some(rel_path.to_string());
                self.lines = if content.is_empty() {
                    vec![String::new()]
                } else {
                    content.lines().map(|l| l.to_string()).collect()
                };
                self.cursor_row = 0;
                self.cursor_col = 0;
                self.scroll_y = 0;
                self.dirty = false;
                self.status_msg = format!("Opened {}", rel_path);
            }
            Err(err) => {
                self.status_msg = format!("Error: {}", err);
            }
        }
    }

    fn save_active_note(&mut self, backend: &Backend) {
        let Some(rel) = self.active_note.clone() else {
            return;
        };
        let mut content = self.lines.join("\n");
        if !content.ends_with('\n') {
            content.push('\n');
        }
        match backend.write_note(&rel, &content) {
            Ok(_) => {
                self.dirty = false;
                self.status_msg = format!("Saved {} ✓", rel);
            }
            Err(err) => {
                self.status_msg = format!("Save failed: {}", err);
            }
        }
    }

    fn activate_selected(&mut self, backend: &Backend) {
        let Some(idx) = self.list_state.selected() else {
            return;
        };
        match self.sidebar_mode {
            SidebarMode::Files => {
                if let Some(rel) = self.files.get(idx).cloned() {
                    self.open_note(backend, &rel);
                }
            }
            SidebarMode::Tabs => {
                if let Some(rel) = self.open_tabs.get(idx).cloned() {
                    self.open_note(backend, &rel);
                }
            }
            SidebarMode::Search => {
                if let Some((rel, line, _)) = self.search_results.get(idx).cloned() {
                    self.open_note(backend, &rel);
                    self.cursor_row = line.saturating_sub(1).min(self.lines.len().saturating_sub(1));
                    self.scroll_y = self.cursor_row.saturating_sub(4) as u16;
                }
            }
            SidebarMode::Todos => {
                if let Some(todo) = self.todos.get(idx).cloned() {
                    match backend.todos_action(&json!({ "action": "toggle", "id": todo.id })) {
                        Ok(_) => {
                            self.refresh_tabs_and_todos(backend);
                            self.status_msg = format!("Toggled todo: {}", todo.title);
                        }
                        Err(e) => self.status_msg = format!("Error: {}", e),
                    }
                }
            }
        }
    }

    fn handle_edit_key(&mut self, code: KeyCode, mods: KeyModifiers, backend: &Backend) {
        if mods.contains(KeyModifiers::CONTROL) && matches!(code, KeyCode::Char('s')) {
            self.save_active_note(backend);
            return;
        }
        match code {
            KeyCode::Esc => {
                self.input_mode = InputMode::Browse;
                self.status_msg = if self.dirty {
                    "Exited Edit (unsaved — press Ctrl+S or w to save)".to_string()
                } else {
                    "Browse mode".to_string()
                };
            }
            KeyCode::Up => {
                self.cursor_row = self.cursor_row.saturating_sub(1);
                self.clamp_cursor_col();
            }
            KeyCode::Down => {
                if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.clamp_cursor_col();
                }
            }
            KeyCode::Left => {
                if self.cursor_col > 0 {
                    self.cursor_col -= 1;
                } else if self.cursor_row > 0 {
                    self.cursor_row -= 1;
                    self.cursor_col = self.lines[self.cursor_row].chars().count();
                }
            }
            KeyCode::Right => {
                let len = self.lines[self.cursor_row].chars().count();
                if self.cursor_col < len {
                    self.cursor_col += 1;
                } else if self.cursor_row + 1 < self.lines.len() {
                    self.cursor_row += 1;
                    self.cursor_col = 0;
                }
            }
            KeyCode::Home => self.cursor_col = 0,
            KeyCode::End => self.cursor_col = self.lines[self.cursor_row].chars().count(),
            KeyCode::Enter => {
                let line = &self.lines[self.cursor_row];
                let byte_ix = char_to_byte_idx(line, self.cursor_col);
                let tail = line[byte_ix..].to_string();
                self.lines[self.cursor_row].truncate(byte_ix);
                self.cursor_row += 1;
                self.lines.insert(self.cursor_row, tail);
                self.cursor_col = 0;
                self.dirty = true;
            }
            KeyCode::Backspace => {
                if self.cursor_col > 0 {
                    let line = &mut self.lines[self.cursor_row];
                    let start = char_to_byte_idx(line, self.cursor_col - 1);
                    let end = char_to_byte_idx(line, self.cursor_col);
                    line.replace_range(start..end, "");
                    self.cursor_col -= 1;
                    self.dirty = true;
                } else if self.cursor_row > 0 {
                    let tail = self.lines.remove(self.cursor_row);
                    self.cursor_row -= 1;
                    self.cursor_col = self.lines[self.cursor_row].chars().count();
                    self.lines[self.cursor_row].push_str(&tail);
                    self.dirty = true;
                }
            }
            KeyCode::Delete => {
                let len = self.lines[self.cursor_row].chars().count();
                if self.cursor_col < len {
                    let line = &mut self.lines[self.cursor_row];
                    let start = char_to_byte_idx(line, self.cursor_col);
                    let end = char_to_byte_idx(line, self.cursor_col + 1);
                    line.replace_range(start..end, "");
                    self.dirty = true;
                } else if self.cursor_row + 1 < self.lines.len() {
                    let next = self.lines.remove(self.cursor_row + 1);
                    self.lines[self.cursor_row].push_str(&next);
                    self.dirty = true;
                }
            }
            KeyCode::Tab => {
                let line = &mut self.lines[self.cursor_row];
                let byte_ix = char_to_byte_idx(line, self.cursor_col);
                line.insert_str(byte_ix, "  ");
                self.cursor_col += 2;
                self.dirty = true;
            }
            KeyCode::Char(ch) if !mods.contains(KeyModifiers::CONTROL) => {
                let line = &mut self.lines[self.cursor_row];
                let byte_ix = char_to_byte_idx(line, self.cursor_col);
                line.insert(byte_ix, ch);
                self.cursor_col += 1;
                self.dirty = true;
            }
            _ => {}
        }
        // Keep cursor in viewport
        let cur = self.cursor_row as u16;
        if cur < self.scroll_y {
            self.scroll_y = cur;
        } else if cur > self.scroll_y.saturating_add(24) {
            self.scroll_y = cur.saturating_sub(24);
        }
    }

    fn clamp_cursor_col(&mut self) {
        let len = self
            .lines
            .get(self.cursor_row)
            .map(|l| l.chars().count())
            .unwrap_or(0);
        self.cursor_col = self.cursor_col.min(len);
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn run_tui(backend: &Backend) -> Result<(), String> {
    let mut app = TuiApp::new(backend)?;

    enable_raw_mode().map_err(|e| e.to_string())?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen).map_err(|e| e.to_string())?;
    let term_backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(term_backend).map_err(|e| e.to_string())?;

    let loop_res = run_tui_loop(&mut terminal, &mut app, backend);

    let _ = disable_raw_mode();
    let _ = execute!(terminal.backend_mut(), LeaveAlternateScreen);
    let _ = terminal.show_cursor();
    loop_res
}

fn run_tui_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut TuiApp,
    backend: &Backend,
) -> Result<(), String> {
    loop {
        if let Some(ref rx) = app.update_rx {
            if let Ok(latest) = rx.try_recv() {
                app.update_banner = Some(latest);
                app.update_rx = None;
            }
        }
        terminal.draw(|f| draw_tui(f, app)).map_err(|e| e.to_string())?;

        if !event::poll(Duration::from_millis(120)).map_err(|e| e.to_string())? {
            continue;
        }
        let Event::Key(key) = event::read().map_err(|e| e.to_string())? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        match app.input_mode {
            InputMode::Edit => app.handle_edit_key(key.code, key.modifiers, backend),
            InputMode::SearchInput
            | InputMode::NewNoteInput
            | InputMode::NewTodoInput
            | InputMode::AiChatInput => {
                match key.code {
                    KeyCode::Esc => {
                        app.input_mode = InputMode::Browse;
                        app.prompt_buf.clear();
                    }
                    KeyCode::Backspace => {
                        app.prompt_buf.pop();
                    }
                    KeyCode::Enter => {
                        let text = app.prompt_buf.trim().to_string();
                        let mode = app.input_mode;
                        app.input_mode = InputMode::Browse;
                        app.prompt_buf.clear();
                        if !text.is_empty() {
                            match mode {
                                InputMode::AiChatInput => {
                                    app.ai_open = true;
                                    app.ai_messages.push(AiChatMessage {
                                        ts: chrono::Local::now().timestamp(),
                                        role: AiRole::User,
                                        content: text.clone(),
                                        tool_trace: Vec::new(),
                                        device: String::new(),
                                    });
                                    app.status_msg = "AI thinking & running vault tools…".to_string();
                                    let _ = terminal.draw(|f| draw_tui(f, app));
                                    let sid_opt = if app.ai_session_id.is_empty() {
                                        None
                                    } else {
                                        Some(app.ai_session_id.as_str())
                                    };
                                    match backend.ai_chat(sid_opt, &text, None) {
                                        Ok(v) => {
                                            if let Some(s) = v["session_id"].as_str() {
                                                app.ai_session_id = s.to_string();
                                            }
                                            if let Ok(msgs) = serde_json::from_value::<Vec<AiChatMessage>>(
                                                v["messages"].clone(),
                                            ) {
                                                app.ai_messages = msgs;
                                            }
                                            let modified: Vec<String> = v["modified_files"]
                                                .as_array()
                                                .cloned()
                                                .unwrap_or_default()
                                                .into_iter()
                                                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                                .collect();
                                            if !modified.is_empty() {
                                                app.refresh_all(backend);
                                                app.status_msg =
                                                    format!("AI updated: {}", modified.join(", "));
                                            } else {
                                                app.status_msg = "AI reply received (x: toggle tools, i: ask again)".to_string();
                                            }
                                        }
                                        Err(e) => {
                                            app.ai_messages.push(AiChatMessage {
                                                ts: chrono::Local::now().timestamp(),
                                                role: AiRole::Assistant,
                                                content: format!("⚠ {}", e),
                                                tool_trace: Vec::new(),
                                                device: String::new(),
                                            });
                                            app.status_msg = format!("AI error: {}", e);
                                        }
                                    }
                                }
                                InputMode::SearchInput => match backend.search(&text, false, false) {
                                    Ok(v) => {
                                        let mut results = Vec::new();
                                        if let Some(hits) = v["hits"].as_array() {
                                            for h in hits {
                                                let rel =
                                                    h["rel_path"].as_str().unwrap_or("").to_string();
                                                if let Some(ms) = h["matches"].as_array() {
                                                    for m in ms {
                                                        results.push((
                                                            rel.clone(),
                                                            m["line"].as_u64().unwrap_or(1) as usize,
                                                            m["text"]
                                                                .as_str()
                                                                .unwrap_or("")
                                                                .to_string(),
                                                        ));
                                                    }
                                                }
                                            }
                                        }
                                        app.status_msg =
                                            format!("Search '{}': {} hit(s)", text, results.len());
                                        app.search_results = results;
                                        app.sidebar_mode = SidebarMode::Search;
                                        app.clamp_selection();
                                    }
                                    Err(err) => app.status_msg = format!("Search error: {}", err),
                                },
                                InputMode::NewNoteInput => {
                                    let rel = if text.contains('.') {
                                        text
                                    } else {
                                        format!("{}.md", text)
                                    };
                                    let stem = rel
                                        .rsplit('/')
                                        .next()
                                        .unwrap_or(&rel)
                                        .split('.')
                                        .next()
                                        .unwrap_or("Untitled");
                                    let init = if rel.ends_with(".md") {
                                        format!("# {}\n\n", stem)
                                    } else {
                                        String::new()
                                    };
                                    match backend.write_note(&rel, &init) {
                                        Ok(_) => {
                                            app.refresh_all(backend);
                                            app.open_note(backend, &rel);
                                            app.input_mode = InputMode::Edit;
                                            app.status_msg =
                                                format!("Created {} (EDIT mode — Ctrl+S save)", rel);
                                        }
                                        Err(e) => app.status_msg = format!("Create failed: {}", e),
                                    }
                                }
                                InputMode::NewTodoInput => {
                                    match backend
                                        .todos_action(&json!({ "action": "add", "title": text }))
                                    {
                                        Ok(_) => {
                                            app.refresh_tabs_and_todos(backend);
                                            app.sidebar_mode = SidebarMode::Todos;
                                            app.clamp_selection();
                                            app.status_msg = format!("Added todo: {}", text);
                                        }
                                        Err(e) => app.status_msg = format!("Error: {}", e),
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    KeyCode::Char(c) => app.prompt_buf.push(c),
                    _ => {}
                }
            }
            InputMode::Browse => {
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(key.code, KeyCode::Char('s'))
                {
                    app.save_active_note(backend);
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Down | KeyCode::Char('j') => app.move_selection(1),
                    KeyCode::Up | KeyCode::Char('k') => app.move_selection(-1),
                    KeyCode::Enter | KeyCode::Char(' ') => app.activate_selected(backend),
                    KeyCode::Char('J') | KeyCode::PageDown => {
                        if app.ai_open {
                            app.ai_scroll_y = app.ai_scroll_y.saturating_add(5);
                        } else {
                            app.scroll_y = app.scroll_y.saturating_add(6);
                        }
                    }
                    KeyCode::Char('K') | KeyCode::PageUp => {
                        if app.ai_open {
                            app.ai_scroll_y = app.ai_scroll_y.saturating_sub(5);
                        } else {
                            app.scroll_y = app.scroll_y.saturating_sub(6);
                        }
                    }
                    KeyCode::Char('c') => {
                        app.ai_open = !app.ai_open;
                        if app.ai_open {
                            app.refresh_ai(backend);
                            app.status_msg =
                                "AI Chat — i: ask, N: new chat, H: switch session, x: toggle tools, c: close"
                                    .to_string();
                        } else {
                            app.status_msg = "Returned to Note Viewer".to_string();
                        }
                    }
                    KeyCode::Char('N') if app.ai_open => {
                        app.ai_session_id.clear();
                        app.ai_messages.clear();
                        app.ai_scroll_y = 0;
                        app.status_msg = "Started new AI chat session".to_string();
                    }
                    KeyCode::Char('H') if app.ai_open => {
                        if !app.ai_sessions.is_empty() {
                            let cur_idx = app
                                .ai_sessions
                                .iter()
                                .position(|(id, _)| id == &app.ai_session_id)
                                .unwrap_or(0);
                            let next_idx = (cur_idx + 1) % app.ai_sessions.len();
                            let (next_id, next_title) = app.ai_sessions[next_idx].clone();
                            app.ai_session_id = next_id.clone();
                            if let Ok(msgs) = backend.ai_load_session(&next_id) {
                                app.ai_messages = msgs;
                                app.ai_scroll_y = 0;
                            }
                            app.status_msg = format!("Switched AI session: {}", next_title);
                        }
                    }
                    KeyCode::Char('x') if app.ai_open => {
                        app.ai_show_tools = !app.ai_show_tools;
                    }
                    KeyCode::Char('e') | KeyCode::Char('i') => {
                        if app.ai_open {
                            app.input_mode = InputMode::AiChatInput;
                            app.prompt_buf.clear();
                        } else if app.active_note.is_some() {
                            app.input_mode = InputMode::Edit;
                            app.status_msg =
                                "EDIT mode — type freely, Ctrl+S save, Esc exit".to_string();
                        }
                    }
                    KeyCode::Char('w') => app.save_active_note(backend),
                    KeyCode::Char('/') => {
                        app.input_mode = InputMode::SearchInput;
                        app.prompt_buf.clear();
                    }
                    KeyCode::Char('n') => {
                        app.input_mode = InputMode::NewNoteInput;
                        app.prompt_buf.clear();
                    }
                    KeyCode::Char('a') => {
                        app.input_mode = InputMode::NewTodoInput;
                        app.prompt_buf.clear();
                    }
                    KeyCode::Char('f') => {
                        app.sidebar_mode = SidebarMode::Files;
                        app.clamp_selection();
                    }
                    KeyCode::Char('t') => {
                        app.refresh_tabs_and_todos(backend);
                        app.sidebar_mode = SidebarMode::Tabs;
                        app.clamp_selection();
                    }
                    KeyCode::Char('T') => {
                        app.refresh_tabs_and_todos(backend);
                        app.sidebar_mode = SidebarMode::Todos;
                        app.clamp_selection();
                    }
                    KeyCode::Char('r') => app.refresh_all(backend),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

fn draw_tui(f: &mut ratatui::Frame, app: &mut TuiApp) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(5),
            Constraint::Length(2),
        ])
        .split(f.area());

    // 1. Top header bar
    let mode_tag = match app.input_mode {
        InputMode::Browse => (" BROWSE ", Color::Blue),
        InputMode::Edit => (" EDIT ", Color::Green),
        InputMode::SearchInput => (" SEARCH ", Color::Yellow),
        InputMode::NewNoteInput => (" NEW NOTE ", Color::Magenta),
        InputMode::NewTodoInput => (" NEW TODO ", Color::Cyan),
        InputMode::AiChatInput => (" AI CHAT ", Color::LightMagenta),
    };
    let dirty_mark = if app.dirty { " [modified]" } else { "" };
    let mut top_spans = vec![
        Span::styled(
            mode_tag.0,
            Style::default()
                .fg(Color::Black)
                .bg(mode_tag.1)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            &app.connection_title,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(dirty_mark, Style::default().fg(Color::Yellow)),
    ];
    if let Some(ref ver) = app.update_banner {
        top_spans.push(Span::raw(" "));
        top_spans.push(Span::styled(
            format!(" ↑ {} (`mid-cli update`) ", ver),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ));
    }
    let top_line = Line::from(top_spans);
    f.render_widget(Paragraph::new(top_line), chunks[0]);

    // 2. Main split: Sidebar (30%) | Editor/Viewer (70%)
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(chunks[1]);

    let (sb_title, items): (String, Vec<ListItem>) = match app.sidebar_mode {
        SidebarMode::Files => (
            format!(" Files ({}) [f] ", app.files.len()),
            app.files
                .iter()
                .map(|p| ListItem::new(Line::from(p.as_str())))
                .collect(),
        ),
        SidebarMode::Tabs => (
            format!(" Open GUI Tabs ({}) [t] ", app.open_tabs.len()),
            app.open_tabs
                .iter()
                .map(|p| ListItem::new(Line::from(p.as_str())))
                .collect(),
        ),
        SidebarMode::Search => (
            format!(" Search Hits ({}) [/] ", app.search_results.len()),
            app.search_results
                .iter()
                .map(|(rel, ln, txt)| ListItem::new(Line::from(format!("{}:{} {}", rel, ln, txt))))
                .collect(),
        ),
        SidebarMode::Todos => (
            format!(" Todos ({}) [T] ", app.todos.len()),
            app.todos
                .iter()
                .map(|t| {
                    let prefix = if t.done { "[x] " } else { "[ ] " };
                    let style = if t.done {
                        Style::default().fg(Color::DarkGray)
                    } else {
                        Style::default().fg(Color::White)
                    };
                    ListItem::new(Line::from(Span::styled(
                        format!("{}{}", prefix, t.title),
                        style,
                    )))
                })
                .collect(),
        ),
    };

    let sidebar = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(sb_title)
                .border_style(Style::default().fg(if app.input_mode == InputMode::Browse {
                    Color::Cyan
                } else {
                    Color::DarkGray
                })),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Blue)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(sidebar, body[0], &mut app.list_state);

    // Right pane: either AI Chat panel (`c`) or Note Editor/Viewer
    if app.ai_open {
        let model_disp = if app.ai_model.is_empty() {
            "default"
        } else {
            app.ai_model.as_str()
        };
        let ai_title = format!(
            " ✨ AI Chat ({}) · {} session(s) [i:Ask N:New H:History x:Tools c:Close] ",
            model_disp,
            app.ai_sessions.len()
        );
        let mut chat_lines: Vec<Line> = Vec::new();
        if app.ai_messages.is_empty() {
            chat_lines.push(Line::from(Span::styled(
                "Press 'i' to ask AI to search, read, summarize, or edit notes in your vault.",
                Style::default().fg(Color::DarkGray),
            )));
            chat_lines.push(Line::from(Span::styled(
                "Sessions auto-save as JSONL in .mid/chats/.",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for msg in &app.ai_messages {
                if msg.role == AiRole::User {
                    chat_lines.push(Line::from(Span::styled(
                        "▸ You:",
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    )));
                    for l in msg.content.lines() {
                        chat_lines.push(Line::from(format!("  {}", l)));
                    }
                } else {
                    chat_lines.push(Line::from(Span::styled(
                        "✦ MiD AI:",
                        Style::default()
                            .fg(Color::Magenta)
                            .add_modifier(Modifier::BOLD),
                    )));
                    if !msg.tool_trace.is_empty() {
                        if app.ai_show_tools {
                            for tr in &msg.tool_trace {
                                chat_lines.push(Line::from(Span::styled(
                                    format!("  ✓ {}", tr),
                                    Style::default().fg(Color::DarkGray),
                                )));
                            }
                        } else {
                            chat_lines.push(Line::from(Span::styled(
                                format!("  [⚡ {} tool call(s) — press x to expand]", msg.tool_trace.len()),
                                Style::default().fg(Color::DarkGray),
                            )));
                        }
                    }
                    for l in msg.content.lines() {
                        chat_lines.push(Line::from(format!("  {}", l)));
                    }
                }
                chat_lines.push(Line::from(""));
            }
        }
        let chat_widget = Paragraph::new(chat_lines)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(ai_title)
                    .border_style(Style::default().fg(Color::Magenta)),
            )
            .scroll((app.ai_scroll_y, 0))
            .wrap(Wrap { trim: false });
        f.render_widget(chat_widget, body[1]);
    } else {
    // Editor / Viewer pane
    let note_title = app
        .active_note
        .as_deref()
        .map(|p| format!(" {} {} ", p, if app.dirty { "•" } else { "" }))
        .unwrap_or_else(|| " MiD Viewer ".to_string());
    let styled_lines: Vec<Line> = app
        .lines
        .iter()
        .enumerate()
        .map(|(idx, line)| {
            let is_cur = app.input_mode == InputMode::Edit && idx == app.cursor_row;
            let num = Span::styled(
                format!("{:>4} ", idx + 1),
                Style::default().fg(if is_cur { Color::Yellow } else { Color::DarkGray }),
            );
            let trimmed = line.trim_start();
            let text_style = if trimmed.starts_with('#') {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else if trimmed.starts_with('>') {
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::ITALIC)
            } else if trimmed.starts_with("```") || trimmed.starts_with("$$") {
                Style::default().fg(Color::Magenta)
            } else if trimmed.starts_with("- [x]") || trimmed.starts_with("- [X]") {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default().fg(Color::White)
            };

            if is_cur {
                let b = char_to_byte_idx(line, app.cursor_col);
                let before = &line[..b];
                let mut chars = line[b..].chars();
                let ch = chars
                    .next()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| " ".to_string());
                let after = chars.as_str();
                Line::from(vec![
                    num,
                    Span::styled(before.to_string(), text_style),
                    Span::styled(
                        ch,
                        Style::default().fg(Color::Black).bg(Color::Green),
                    ),
                    Span::styled(after.to_string(), text_style),
                ])
            } else {
                Line::from(vec![num, Span::styled(line.clone(), text_style)])
            }
        })
        .collect();

    let editor = Paragraph::new(styled_lines)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(note_title)
                .border_style(Style::default().fg(if app.input_mode == InputMode::Edit {
                    Color::Green
                } else {
                    Color::DarkGray
                })),
        )
        .scroll((app.scroll_y, 0))
        .wrap(Wrap { trim: false });
    f.render_widget(editor, body[1]);
    }

    // 3. Bottom status / prompt bar
    let footer_text = match app.input_mode {
        InputMode::SearchInput => Line::from(vec![
            Span::styled(" / Search: ", Style::default().fg(Color::Yellow)),
            Span::raw(format!("{}█", app.prompt_buf)),
        ]),
        InputMode::NewNoteInput => Line::from(vec![
            Span::styled(" + New note path: ", Style::default().fg(Color::Magenta)),
            Span::raw(format!("{}█", app.prompt_buf)),
        ]),
        InputMode::NewTodoInput => Line::from(vec![
            Span::styled(" + New todo: ", Style::default().fg(Color::Cyan)),
            Span::raw(format!("{}█", app.prompt_buf)),
        ]),
        InputMode::AiChatInput => Line::from(vec![
            Span::styled(" ✨ Ask AI: ", Style::default().fg(Color::Magenta)),
            Span::raw(format!("{}█", app.prompt_buf)),
        ]),
        _ => Line::from(vec![
            Span::styled(
                format!(" {} ", app.status_msg),
                Style::default().fg(Color::White),
            ),
            Span::styled(
                " | c:AI  f:Files  t:Tabs  T:Todos  /:Search  e:Edit  n:New  r:Refresh  q:Quit",
                Style::default().fg(Color::DarkGray),
            ),
        ]),
    };
    f.render_widget(Paragraph::new(footer_text), chunks[2]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_config_saves_loads_and_resolves_profiles() {
        let tmp = std::env::temp_dir().join(format!("mid_clicfg_{}.json", uuid::Uuid::new_v4()));
        let mut cfg = CliConfig {
            default_profile: "win".to_string(),
            remote: "http://127.0.0.1:3927".to_string(),
            token: String::new(),
            password: String::new(),
            vault: String::new(),
            profiles: BTreeMap::new(),
        };
        cfg.profiles.insert(
            "win".to_string(),
            CliProfile {
                remote: "http://192.168.1.20:3927".to_string(),
                token: String::new(),
                password: "win-secret".to_string(),
                vault: String::new(),
            },
        );
        cfg.profiles.insert(
            "mbp".to_string(),
            CliProfile {
                remote: "http://192.168.1.30:3927".to_string(),
                token: "mbp-tok".to_string(),
                password: String::new(),
                vault: String::new(),
            },
        );
        cfg.save_to(&tmp).unwrap();

        let reloaded = CliConfig::load_from(&tmp);
        let (r_def, a_def, _) = reloaded.resolve(None);
        assert_eq!(r_def.as_deref(), Some("http://192.168.1.20:3927"));
        assert_eq!(a_def, "win-secret");

        let (r_mbp, a_mbp, _) = reloaded.resolve(Some("mbp"));
        assert_eq!(r_mbp.as_deref(), Some("http://192.168.1.30:3927"));
        assert_eq!(a_mbp, "mbp-tok");

        let _ = fs::remove_file(&tmp);
    }
}
