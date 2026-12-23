use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use mid_core::ai::{
    ActiveNoteSnapshot, AiChatMessage, AiRole, append_chat_message, execute_native_tool,
    list_chat_sessions, load_chat_session, load_workspace_state, new_session_id, run_agent_turn,
};
use mid_core::config::AppConfig;
use mid_core::http_client::{http_agent, read_response_string};
use mid_core::http_server::run_http_server_blocking;
use mid_core::mcp::run_stdio_server;
use mid_core::parser::{
    MdBlock, MdInline, YamlDisplayValue, extract_nested_markdown_blocks_if_table,
    parse_markdown_blocks, pretty_math_text, split_frontmatter,
};
use mid_core::search::fuzzy_score_lower;
use mid_core::todo::DEFAULT_TODO_FILENAME;
use mid_core::updater::{
    CURRENT_VERSION, UpdateCheck, check_for_update, download_and_install_update,
};
use mid_core::vault::Vault;
use mid_core::vim::{VimBuffer, VimCommandResult, VimMode};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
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
        let agent = http_agent(10, 120);
        let mut req = agent.request(method, &url).set("Accept", "application/json");
        if !token.trim().is_empty() {
            req = req.set("Authorization", &format!("Bearer {}", token.trim()));
        }

        let resp_res = if let Some(body) = json_body {
            let s = serde_json::to_string(body).map_err(|e| e.to_string())?;
            req.set("Content-Type", "application/json")
                .send_bytes(s.as_bytes())
        } else {
            req.call()
        };

        let stdout = match resp_res {
            Ok(resp) => read_response_string(resp)?,
            Err(ureq::Error::Status(_code, resp)) => read_response_string(resp)?,
            Err(ureq::Error::Transport(t)) => return Err(format!("HTTP request failed: {}", t)),
        };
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
        self.list_files_with_total(pattern, limit).map(|(f, _)| f)
    }

    fn list_files_with_total(
        &self,
        pattern: Option<&str>,
        limit: usize,
    ) -> Result<(Vec<String>, usize), String> {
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
        let files: Vec<String> = val["files"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        let total = val["total_vault_notes"]
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or(files.len());
        Ok((files, total))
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
// Interactive Terminal UI (TUI) — adaptive Light/Dark theme, Mouse, Ctrl+P, Vim!
// =============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarMode {
    Files,
    Tabs,
    Search,
    Todos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FocusPane {
    Sidebar,
    Content,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContentViewMode {
    Dual,
    Preview,
    Edit,
}

impl ContentViewMode {
    fn cycle(self) -> Self {
        match self {
            Self::Preview => Self::Dual,
            Self::Dual => Self::Edit,
            Self::Edit => Self::Preview,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputMode {
    Browse,
    Edit,
    QuickOpen,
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

#[derive(Clone)]
enum QuickOpenKind {
    File(String),
    Tab(String),
    SearchHit(String, usize),
    Todo(String, String),
    Action(&'static str),
}

#[derive(Clone)]
struct QuickOpenItem {
    label: String,
    badge: &'static str,
    kind: QuickOpenKind,
    score: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionPane {
    Editor,
    Preview,
    AiChat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TextSelection {
    pane: SelectionPane,
    anchor_row: usize,
    anchor_col: usize,
    focus_row: usize,
    focus_col: usize,
    dragging: bool,
}

impl TextSelection {
    fn is_empty(&self) -> bool {
        self.anchor_row == self.focus_row && self.anchor_col == self.focus_col
    }

    fn ordered(&self) -> ((usize, usize), (usize, usize)) {
        let a = (self.anchor_row, self.anchor_col);
        let b = (self.focus_row, self.focus_col);
        if a <= b { (a, b) } else { (b, a) }
    }
}

#[derive(Clone, Debug)]
struct VisualRowInfo {
    plain: String,
    gutter_cols: usize,
    logical_row: usize,
    soft_wrapped: bool,
}

struct TuiApp {
    connection_title: String,
    sidebar_mode: SidebarMode,
    focus_pane: FocusPane,
    view_mode: ContentViewMode,
    input_mode: InputMode,
    files: Vec<String>,
    total_vault_notes: usize,
    open_tabs: Vec<String>,
    search_results: Vec<(String, usize, String)>,
    todos: Vec<TodoRow>,
    list_state: ListState,
    active_note: Option<String>,
    vim: VimBuffer,
    scroll_y: u16,
    preview_scroll_y: u16,
    // Quick Open (`Ctrl+P`) goto anything overlay
    quick_query: String,
    quick_items: Vec<QuickOpenItem>,
    quick_state: ListState,
    // Rendered pane & mode-switcher rects for mouse hit-testing
    btn_preview_area: Rect,
    btn_dual_area: Rect,
    btn_edit_area: Rect,
    sidebar_area: Rect,
    content_area: Rect,
    editor_area: Rect,
    preview_area: Rect,
    ai_area: Rect,
    quick_area: Option<Rect>,
    // Copy-on-select state + exact wrapped visual rows for Preview / Editor / AI Chat
    selection: Option<TextSelection>,
    editor_visual_rows: Vec<VisualRowInfo>,
    preview_visual_rows: Vec<VisualRowInfo>,
    ai_visual_rows: Vec<VisualRowInfo>,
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
        let (files, total_vault_notes) = backend.list_files_with_total(None, 20_000)?;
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
            focus_pane: FocusPane::Sidebar,
            view_mode: ContentViewMode::Preview,
            input_mode: InputMode::Browse,
            files,
            total_vault_notes,
            open_tabs: Vec::new(),
            search_results: Vec::new(),
            todos: Vec::new(),
            list_state,
            active_note: None,
            vim: VimBuffer::from_text("", true),
            scroll_y: 0,
            preview_scroll_y: 0,
            quick_query: String::new(),
            quick_items: Vec::new(),
            quick_state: ListState::default(),
            btn_preview_area: Rect::default(),
            btn_dual_area: Rect::default(),
            btn_edit_area: Rect::default(),
            sidebar_area: Rect::default(),
            content_area: Rect::default(),
            editor_area: Rect::default(),
            preview_area: Rect::default(),
            ai_area: Rect::default(),
            quick_area: None,
            selection: None,
            editor_visual_rows: Vec::new(),
            preview_visual_rows: Vec::new(),
            ai_visual_rows: Vec::new(),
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
            status_msg: "Preview mode — Ctrl+P goto, Cmd+E/Ctrl+E Dual Edit, 1/2/3 view, c AI, / search, q quit"
                .to_string(),
        };
        app.refresh_tabs_and_todos(backend);
        if let Some(first) = app.files.first().cloned() {
            app.open_note(backend, &first);
        }
        Ok(app)
    }

    fn refresh_all(&mut self, backend: &Backend) {
        if let Ok((files, total)) = backend.list_files_with_total(None, 20_000) {
            self.files = files;
            self.total_vault_notes = total;
        }
        self.refresh_tabs_and_todos(backend);
        if self.ai_open {
            self.refresh_ai(backend);
        }
        if let Some(cur) = self.active_note.clone() {
            if !self.vim.dirty {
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

    fn open_quick_open(&mut self, backend: &Backend) {
        self.refresh_tabs_and_todos(backend);
        self.input_mode = InputMode::QuickOpen;
        self.quick_query.clear();
        self.rebuild_quick_open_items(Some(backend));
    }

    fn rebuild_quick_open_items(&mut self, backend: Option<&Backend>) {
        let raw = self.quick_query.trim();
        let (filter_kind, q_str) = if let Some(rest) = raw.strip_prefix('>') {
            ("action", rest.trim())
        } else if let Some(rest) = raw.strip_prefix('@') {
            ("todo", rest.trim())
        } else {
            ("all", raw)
        };
        let q_lower = q_str.to_lowercase();
        let mut results: Vec<QuickOpenItem> = Vec::new();
        let mut seen_files: std::collections::HashSet<String> = std::collections::HashSet::new();

        let actions: &[(&'static str, &'static str)] = &[
            ("view_preview", "View: Preview Only (预览)"),
            ("view_dual", "View: Dual Column — Editor + Preview (双栏)"),
            ("view_edit", "View: Single Column Editor (单栏编辑)"),
            ("new_note", "New Note…"),
            ("new_todo", "New Todo…"),
            ("search", "Full-text Content Search (/)"),
            ("toggle_ai", "Toggle AI Chat Panel"),
            ("save", "Save Current Note"),
            ("refresh", "Refresh Vault"),
            ("show_files", "Sidebar: Files"),
            ("show_tabs", "Sidebar: Open GUI Tabs"),
            ("show_todos", "Sidebar: Todos"),
        ];

        if filter_kind == "action" || (filter_kind == "all" && !q_lower.is_empty()) {
            for &(id, title) in actions {
                let sc = if q_lower.is_empty() {
                    200
                } else if let Some(s) = quick_open_score(&q_lower, title) {
                    s
                } else {
                    continue;
                };
                results.push(QuickOpenItem {
                    label: title.to_string(),
                    badge: "Action",
                    kind: QuickOpenKind::Action(id),
                    score: if filter_kind == "action" { sc + 500 } else { sc },
                });
            }
        }

        let mut file_hit_count = 0usize;
        if filter_kind == "all" {
            for tab in &self.open_tabs {
                let name = tab.rsplit('/').next().unwrap_or(tab);
                let sc = if q_lower.is_empty() {
                    300
                } else {
                    let s_name = quick_open_score(&q_lower, name).map(|s| s + 80);
                    let s_path = quick_open_score(&q_lower, tab);
                    match (s_name, s_path) {
                        (Some(a), Some(b)) => a.max(b),
                        (Some(a), None) => a,
                        (None, Some(b)) => b,
                        (None, None) => continue,
                    }
                };
                seen_files.insert(tab.clone());
                file_hit_count += 1;
                results.push(QuickOpenItem {
                    label: tab.clone(),
                    badge: "Tab",
                    kind: QuickOpenKind::Tab(tab.clone()),
                    score: sc + 40,
                });
            }

            for rel in &self.files {
                if seen_files.contains(rel) {
                    continue;
                }
                let name = rel.rsplit('/').next().unwrap_or(rel);
                let sc = if q_lower.is_empty() {
                    150
                } else {
                    let s_name = quick_open_score(&q_lower, name).map(|s| s + 60);
                    let s_path = quick_open_score(&q_lower, rel);
                    match (s_name, s_path) {
                        (Some(a), Some(b)) => a.max(b),
                        (Some(a), None) => a,
                        (None, Some(b)) => b,
                        (None, None) => continue,
                    }
                };
                seen_files.insert(rel.clone());
                file_hit_count += 1;
                results.push(QuickOpenItem {
                    label: rel.clone(),
                    badge: if rel.ends_with(".todo.md") {
                        "Todo"
                    } else if rel.ends_with(".txt") {
                        "Text"
                    } else {
                        "Note"
                    },
                    kind: QuickOpenKind::File(rel.clone()),
                    score: sc,
                });
            }

            // Backwards-compatible server fallback: if connected to an older remote server
            // whose `/api/files` was capped at 300 notes, query `/api/files?pattern=<q>` so
            // notes beyond the first 300 (e.g. Chinese folders & Notes/) are still found!
            if !q_str.is_empty() && self.files.len() < self.total_vault_notes {
                if let Some(be) = backend {
                    if let Ok(remote_matches) = be.list_files(Some(q_str), 200) {
                        for rel in remote_matches {
                            if !seen_files.insert(rel.clone()) {
                                continue;
                            }
                            let name = rel.rsplit('/').next().unwrap_or(&rel);
                            let sc = quick_open_score(&q_lower, name)
                                .map(|s| s + 60)
                                .or_else(|| quick_open_score(&q_lower, &rel))
                                .unwrap_or(320);
                            file_hit_count += 1;
                            results.push(QuickOpenItem {
                                label: rel.clone(),
                                badge: if rel.ends_with(".todo.md") {
                                    "Todo"
                                } else if rel.ends_with(".txt") {
                                    "Text"
                                } else {
                                    "Note"
                                },
                                kind: QuickOpenKind::File(rel),
                                score: sc,
                            });
                        }
                    }
                }
            }

            // Content & YAML `title:` fallback when filename matching returns 0 hits (great for
            // Chinese note titles stored in YAML frontmatter or `# Heading` with ASCII filenames!)
            if !q_str.is_empty() && file_hit_count == 0 {
                if let Some(be) = backend {
                    if let Ok(v) = be.search(q_str, false, false) {
                        if let Some(hits) = v["hits"].as_array() {
                            for h in hits.iter().take(40) {
                                let rel = h["rel_path"].as_str().unwrap_or("").to_string();
                                if rel.is_empty() || !seen_files.insert(rel.clone()) {
                                    continue;
                                }
                                let (line, snippet) = h["matches"]
                                    .as_array()
                                    .and_then(|arr| arr.first())
                                    .map(|m| {
                                        (
                                            m["line"].as_u64().unwrap_or(1) as usize,
                                            m["text"].as_str().unwrap_or("").trim().to_string(),
                                        )
                                    })
                                    .unwrap_or((1, String::new()));
                                let label = if snippet.is_empty() {
                                    rel.clone()
                                } else {
                                    format!("{} · {}", rel, snippet)
                                };
                                results.push(QuickOpenItem {
                                    label,
                                    badge: "Match",
                                    kind: QuickOpenKind::SearchHit(rel, line),
                                    score: 260,
                                });
                            }
                        }
                    }
                }
            }
        }

        if filter_kind == "todo" || (filter_kind == "all" && !q_lower.is_empty()) {
            for td in &self.todos {
                let sc = if q_lower.is_empty() {
                    200
                } else if let Some(s) = quick_open_score(&q_lower, &td.title) {
                    s
                } else {
                    continue;
                };
                let mark = if td.done { "[x] " } else { "[ ] " };
                results.push(QuickOpenItem {
                    label: format!("{}{}", mark, td.title),
                    badge: "Task",
                    kind: QuickOpenKind::Todo(td.id.clone(), td.title.clone()),
                    score: if filter_kind == "todo" { sc + 400 } else { sc - 10 },
                });
            }
        }

        results.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.label.cmp(&b.label)));
        results.truncate(80);
        self.quick_items = results;
        if self.quick_items.is_empty() {
            self.quick_state.select(None);
        } else {
            self.quick_state.select(Some(0));
        }
    }

    fn execute_quick_open_selected(&mut self, backend: &Backend) {
        let Some(idx) = self.quick_state.selected() else {
            self.input_mode = InputMode::Browse;
            return;
        };
        let Some(item) = self.quick_items.get(idx).cloned() else {
            self.input_mode = InputMode::Browse;
            return;
        };
        self.input_mode = InputMode::Browse;
        match item.kind {
            QuickOpenKind::File(rel) | QuickOpenKind::Tab(rel) => {
                self.ai_open = false;
                self.open_note(backend, &rel);
                self.focus_pane = FocusPane::Content;
                if let Some(fidx) = self.files.iter().position(|f| f == &rel) {
                    self.sidebar_mode = SidebarMode::Files;
                    self.list_state.select(Some(fidx));
                }
            }
            QuickOpenKind::SearchHit(rel, line) => {
                self.ai_open = false;
                self.open_note(backend, &rel);
                let row = line
                    .saturating_sub(1)
                    .min(self.vim.lines.len().saturating_sub(1));
                self.vim.set_cursor(row, 0);
                self.scroll_y = row.saturating_sub(4) as u16;
                self.preview_scroll_y = row.saturating_sub(4) as u16;
                self.focus_pane = FocusPane::Content;
                if let Some(fidx) = self.files.iter().position(|f| f == &rel) {
                    self.sidebar_mode = SidebarMode::Files;
                    self.list_state.select(Some(fidx));
                }
            }
            QuickOpenKind::Todo(id, title) => {
                if backend
                    .todos_action(&json!({ "action": "toggle", "id": id }))
                    .is_ok()
                {
                    self.refresh_tabs_and_todos(backend);
                    self.sidebar_mode = SidebarMode::Todos;
                    self.clamp_selection();
                    self.status_msg = format!("Toggled todo: {}", title);
                }
            }
            QuickOpenKind::Action(act) => match act {
                "view_dual" => self.set_view_mode(ContentViewMode::Dual, false),
                "view_preview" => self.set_view_mode(ContentViewMode::Preview, false),
                "view_edit" => self.set_view_mode(ContentViewMode::Edit, false),
                "new_note" => {
                    self.input_mode = InputMode::NewNoteInput;
                    self.prompt_buf.clear();
                }
                "new_todo" => {
                    self.input_mode = InputMode::NewTodoInput;
                    self.prompt_buf.clear();
                }
                "search" => {
                    self.input_mode = InputMode::SearchInput;
                    self.prompt_buf.clear();
                }
                "toggle_ai" => {
                    self.ai_open = !self.ai_open;
                    if self.ai_open {
                        self.focus_pane = FocusPane::Content;
                        self.refresh_ai(backend);
                    }
                }
                "save" => self.save_active_note(backend),
                "refresh" => self.refresh_all(backend),
                "show_files" => {
                    self.sidebar_mode = SidebarMode::Files;
                    self.focus_pane = FocusPane::Sidebar;
                    self.clamp_selection();
                }
                "show_tabs" => {
                    self.refresh_tabs_and_todos(backend);
                    self.sidebar_mode = SidebarMode::Tabs;
                    self.focus_pane = FocusPane::Sidebar;
                    self.clamp_selection();
                }
                "show_todos" => {
                    self.refresh_tabs_and_todos(backend);
                    self.sidebar_mode = SidebarMode::Todos;
                    self.focus_pane = FocusPane::Sidebar;
                    self.clamp_selection();
                }
                _ => {}
            },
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

    fn scroll_content(&mut self, delta: isize) {
        if self.ai_open {
            let next = (self.ai_scroll_y as isize + delta).max(0) as u16;
            self.ai_scroll_y = next;
        } else if self.view_mode == ContentViewMode::Preview {
            let next = (self.preview_scroll_y as isize + delta).max(0) as u16;
            self.preview_scroll_y = next;
        } else {
            let max_y = self.vim.lines.len().saturating_sub(1) as isize;
            let next = (self.scroll_y as isize + delta).clamp(0, max_y) as u16;
            self.scroll_y = next;
            if self.view_mode == ContentViewMode::Dual {
                let pnext = (self.preview_scroll_y as isize + delta).max(0) as u16;
                self.preview_scroll_y = pnext;
            }
        }
    }

    fn open_note(&mut self, backend: &Backend, rel_path: &str) {
        self.selection = None;
        match backend.read_note(rel_path) {
            Ok(content) => {
                self.active_note = Some(rel_path.to_string());
                self.vim = VimBuffer::from_text(&content, true);
                self.scroll_y = 0;
                self.preview_scroll_y = 0;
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
        let content = self.vim.to_text();
        match backend.write_note(&rel, &content) {
            Ok(_) => {
                self.vim.dirty = false;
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
                    self.ai_open = false;
                    self.open_note(backend, &rel);
                }
            }
            SidebarMode::Tabs => {
                if let Some(rel) = self.open_tabs.get(idx).cloned() {
                    self.ai_open = false;
                    self.open_note(backend, &rel);
                }
            }
            SidebarMode::Search => {
                if let Some((rel, line, _)) = self.search_results.get(idx).cloned() {
                    self.ai_open = false;
                    self.open_note(backend, &rel);
                    let row = line
                        .saturating_sub(1)
                        .min(self.vim.lines.len().saturating_sub(1));
                    self.vim.set_cursor(row, 0);
                    self.scroll_y = row.saturating_sub(4) as u16;
                    self.focus_pane = FocusPane::Content;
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

    fn set_view_mode(&mut self, mode: ContentViewMode, start_edit: bool) {
        self.selection = None;
        self.ai_open = false;
        self.view_mode = mode;
        match mode {
            ContentViewMode::Preview => {
                if self.input_mode == InputMode::Edit {
                    self.input_mode = InputMode::Browse;
                }
                self.status_msg =
                    "View: Preview — Cmd+E / Ctrl+E for Dual Edit, 1:Preview 2:Dual 3:Edit"
                        .to_string();
            }
            ContentViewMode::Dual => {
                if start_edit && self.active_note.is_some() {
                    self.enter_vim_edit(false);
                } else {
                    self.status_msg =
                        "View: Dual (Editor + Preview) — 1:Preview 2:Dual 3:Edit".to_string();
                }
            }
            ContentViewMode::Edit => {
                if start_edit && self.active_note.is_some() {
                    self.enter_vim_edit(false);
                } else {
                    self.status_msg =
                        "View: Single Editor — 1:Preview 2:Dual 3:Edit".to_string();
                }
            }
        }
    }

    fn toggle_dual_edit(&mut self) {
        if self.active_note.is_none() {
            return;
        }
        if self.input_mode == InputMode::Edit {
            self.set_view_mode(ContentViewMode::Preview, false);
        } else {
            self.view_mode = ContentViewMode::Dual;
            self.enter_vim_edit(false);
        }
    }

    fn enter_vim_edit(&mut self, start_insert: bool) {
        if self.active_note.is_none() {
            return;
        }
        self.ai_open = false;
        if self.view_mode == ContentViewMode::Preview {
            self.view_mode = ContentViewMode::Dual;
        }
        self.focus_pane = FocusPane::Content;
        self.input_mode = InputMode::Edit;
        self.vim.mode = if start_insert {
            VimMode::Insert
        } else {
            VimMode::Normal
        };
        self.ensure_vim_cursor_visible();
        self.status_msg = if start_insert {
            "VIM INSERT — Esc Normal, Ctrl+S save, Cmd+E Preview".to_string()
        } else {
            "VIM NORMAL (Dual) — i/a/o insert, :w save, Cmd+E/Ctrl+E Preview, Esc browse"
                .to_string()
        };
    }

    fn handle_edit_key(&mut self, code: KeyCode, mods: KeyModifiers, backend: &Backend) {
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let shift = mods.contains(KeyModifiers::SHIFT);
        let alt = mods.contains(KeyModifiers::ALT);
        let super_mod = mods.contains(KeyModifiers::SUPER);

        if ctrl && matches!(code, KeyCode::Char('s')) {
            self.save_active_note(backend);
            return;
        }
        // Cmd+E / Alt+E (any Vim mode) or Ctrl+E (Normal mode) toggles back to Preview
        if ((super_mod || alt) && matches!(code, KeyCode::Char('e') | KeyCode::Char('E')))
            || (ctrl
                && self.vim.mode == VimMode::Normal
                && matches!(code, KeyCode::Char('e') | KeyCode::Char('E')))
        {
            self.toggle_dual_edit();
            return;
        }
        if super_mod || alt {
            match code {
                KeyCode::Char('1') => {
                    self.set_view_mode(ContentViewMode::Preview, false);
                    return;
                }
                KeyCode::Char('2') => {
                    self.set_view_mode(ContentViewMode::Dual, false);
                    return;
                }
                KeyCode::Char('3') => {
                    self.set_view_mode(ContentViewMode::Edit, false);
                    return;
                }
                _ => {}
            }
        }
        if ctrl && matches!(code, KeyCode::Char('p')) && self.vim.mode == VimMode::Normal {
            self.open_quick_open(backend);
            return;
        }
        if self.vim.mode == VimMode::Normal && matches!(code, KeyCode::Esc) {
            self.input_mode = InputMode::Browse;
            self.status_msg = if self.vim.dirty {
                "Browse mode (unsaved — press Ctrl+S or w to save)".to_string()
            } else {
                "Browse mode (Tab/Click switch pane, e/i Vim edit)".to_string()
            };
            return;
        }

        let (key_owned, char_owned): (String, Option<String>) = match code {
            KeyCode::Esc => ("escape".to_string(), None),
            KeyCode::Enter => ("enter".to_string(), None),
            KeyCode::Backspace => ("backspace".to_string(), None),
            KeyCode::Delete => ("delete".to_string(), None),
            KeyCode::Tab => ("tab".to_string(), None),
            KeyCode::Left => ("left".to_string(), None),
            KeyCode::Right => ("right".to_string(), None),
            KeyCode::Up => ("up".to_string(), None),
            KeyCode::Down => ("down".to_string(), None),
            KeyCode::Home => ("home".to_string(), None),
            KeyCode::End => ("end".to_string(), None),
            KeyCode::PageUp => ("pageup".to_string(), None),
            KeyCode::PageDown => ("pagedown".to_string(), None),
            KeyCode::Char(ch) => {
                let s = ch.to_string();
                (ch.to_ascii_lowercase().to_string(), Some(s))
            }
            _ => return,
        };

        let res = self.vim.handle_key_ext(
            &key_owned,
            char_owned.as_deref(),
            ctrl,
            shift,
            alt,
        );
        match res {
            VimCommandResult::Save => self.save_active_note(backend),
            VimCommandResult::QuitTab => {
                self.input_mode = InputMode::Browse;
                self.status_msg = "Returned to Browse mode".to_string();
            }
            VimCommandResult::SaveAndQuit => {
                self.save_active_note(backend);
                self.input_mode = InputMode::Browse;
            }
            VimCommandResult::OpenTodos => {
                self.input_mode = InputMode::Browse;
                self.sidebar_mode = SidebarMode::Todos;
                self.focus_pane = FocusPane::Sidebar;
                self.refresh_tabs_and_todos(backend);
                self.clamp_selection();
            }
            VimCommandResult::Message(msg) => self.status_msg = msg,
            VimCommandResult::SwitchMode(m) => {
                let target = match m {
                    "view" => ContentViewMode::Preview,
                    "dual" => ContentViewMode::Dual,
                    "edit" => ContentViewMode::Edit,
                    _ => self.view_mode.cycle(),
                };
                self.set_view_mode(target, false);
            }
            VimCommandResult::None => {
                if !self.vim.status_hint.is_empty() {
                    self.status_msg = self.vim.status_hint.clone();
                }
            }
        }
        self.ensure_vim_cursor_visible();
    }

    fn ensure_vim_cursor_visible(&mut self) {
        let cur = self.vim.row as u16;
        let view_h = self.content_area.height.saturating_sub(2).max(8);
        if cur < self.scroll_y {
            self.scroll_y = cur;
        } else if cur >= self.scroll_y.saturating_add(view_h) {
            self.scroll_y = cur.saturating_sub(view_h.saturating_sub(1));
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, backend: &Backend) {
        let col = mouse.column;
        let row = mouse.row;
        let in_rect = |r: Rect| {
            r.width > 0
                && r.height > 0
                && col >= r.x
                && col < r.x.saturating_add(r.width)
                && row >= r.y
                && row < r.y.saturating_add(r.height)
        };

        let inner_rect = |r: Rect| -> Rect {
            Rect::new(
                r.x.saturating_add(1),
                r.y.saturating_add(1),
                r.width.saturating_sub(2),
                r.height.saturating_sub(2),
            )
        };

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if self.input_mode == InputMode::QuickOpen {
                    if let Some(cur) = self.quick_state.selected() {
                        self.quick_state.select(Some(cur.saturating_sub(1)));
                    }
                } else if in_rect(self.sidebar_area) {
                    self.move_selection(-3);
                } else if !self.ai_open && in_rect(self.preview_area) {
                    self.preview_scroll_y = self.preview_scroll_y.saturating_sub(3);
                } else if !self.ai_open && in_rect(self.editor_area) {
                    self.scroll_y = self.scroll_y.saturating_sub(3);
                } else if in_rect(self.content_area) {
                    self.scroll_content(-3);
                }
            }
            MouseEventKind::ScrollDown => {
                if self.input_mode == InputMode::QuickOpen {
                    if !self.quick_items.is_empty() {
                        let cur = self.quick_state.selected().unwrap_or(0);
                        self.quick_state
                            .select(Some((cur + 1).min(self.quick_items.len() - 1)));
                    }
                } else if in_rect(self.sidebar_area) {
                    self.move_selection(3);
                } else if !self.ai_open && in_rect(self.preview_area) {
                    let max_y = self.preview_visual_rows.len().saturating_sub(1) as u16;
                    self.preview_scroll_y = self.preview_scroll_y.saturating_add(3).min(max_y);
                } else if !self.ai_open && in_rect(self.editor_area) {
                    let max_y = self
                        .editor_visual_rows
                        .len()
                        .max(self.vim.lines.len())
                        .saturating_sub(1) as u16;
                    self.scroll_y = self.scroll_y.saturating_add(3).min(max_y);
                } else if in_rect(self.content_area) {
                    self.scroll_content(3);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.selection = None;
                if self.input_mode == InputMode::QuickOpen {
                    if let Some(qa) = self.quick_area {
                        if !in_rect(qa) {
                            self.input_mode = InputMode::Browse;
                            return;
                        }
                        // Inner list starts at qa.y + 3 (top border + input line + divider)
                        let list_top = qa.y.saturating_add(3);
                        let list_bottom = qa.y.saturating_add(qa.height.saturating_sub(1));
                        if row >= list_top && row < list_bottom {
                            let idx = self.quick_state.offset() + (row - list_top) as usize;
                            if idx < self.quick_items.len() {
                                self.quick_state.select(Some(idx));
                                self.execute_quick_open_selected(backend);
                            }
                        }
                    }
                    return;
                }

                // Top-bar clickable view mode switcher: [1 Preview] [2 Dual] [3 Edit]
                if in_rect(self.btn_preview_area) {
                    self.set_view_mode(ContentViewMode::Preview, false);
                    return;
                }
                if in_rect(self.btn_dual_area) {
                    self.set_view_mode(ContentViewMode::Dual, true);
                    return;
                }
                if in_rect(self.btn_edit_area) {
                    self.set_view_mode(ContentViewMode::Edit, true);
                    return;
                }

                if in_rect(self.sidebar_area) {
                    if self.input_mode == InputMode::Edit {
                        self.input_mode = InputMode::Browse;
                    }
                    self.focus_pane = FocusPane::Sidebar;
                    let inner_top = self.sidebar_area.y.saturating_add(1);
                    let inner_bottom = self
                        .sidebar_area
                        .y
                        .saturating_add(self.sidebar_area.height.saturating_sub(1));
                    if row >= inner_top && row < inner_bottom {
                        let idx = self.list_state.offset() + (row - inner_top) as usize;
                        if idx < self.current_list_len() {
                            self.list_state.select(Some(idx));
                            self.activate_selected(backend);
                        }
                    }
                } else if in_rect(self.content_area) {
                    self.focus_pane = FocusPane::Content;
                    if !self.ai_open && self.active_note.is_some() && in_rect(self.editor_area) {
                        let inner = inner_rect(self.editor_area);
                        if in_rect(inner) {
                            let vis_row = self.scroll_y as usize + (row - inner.y) as usize;
                            let vis_col = (col - inner.x) as usize;
                            self.selection = Some(TextSelection {
                                pane: SelectionPane::Editor,
                                anchor_row: vis_row,
                                anchor_col: vis_col,
                                focus_row: vis_row,
                                focus_col: vis_col,
                                dragging: true,
                            });
                            let logical_row = self
                                .editor_visual_rows
                                .get(vis_row)
                                .map(|r| r.logical_row)
                                .unwrap_or(vis_row)
                                .min(self.vim.lines.len().saturating_sub(1));
                            let target_col = vis_col.saturating_sub(5);
                            self.vim.set_cursor(logical_row, target_col);
                            if self.input_mode != InputMode::Edit {
                                self.status_msg = format!(
                                    "Editor focused (Ln {}) — drag to copy, e/i Vim edit, 1/2/3 view",
                                    logical_row + 1
                                );
                            }
                        }
                    } else if !self.ai_open && in_rect(self.preview_area) {
                        if self.input_mode == InputMode::Edit {
                            self.input_mode = InputMode::Browse;
                        }
                        let inner = inner_rect(self.preview_area);
                        if in_rect(inner) {
                            let vis_row = self.preview_scroll_y as usize + (row - inner.y) as usize;
                            let vis_col = (col - inner.x) as usize;
                            self.selection = Some(TextSelection {
                                pane: SelectionPane::Preview,
                                anchor_row: vis_row,
                                anchor_col: vis_col,
                                focus_row: vis_row,
                                focus_col: vis_col,
                                dragging: true,
                            });
                        }
                        self.status_msg =
                            "Preview focused — drag to copy, wheel/j/k scroll, Cmd+E/Ctrl+E Dual Edit"
                                .to_string();
                    } else if self.ai_open && in_rect(self.ai_area) {
                        let inner = inner_rect(self.ai_area);
                        if in_rect(inner) {
                            let vis_row = self.ai_scroll_y as usize + (row - inner.y) as usize;
                            let vis_col = (col - inner.x) as usize;
                            self.selection = Some(TextSelection {
                                pane: SelectionPane::AiChat,
                                anchor_row: vis_row,
                                anchor_col: vis_col,
                                focus_row: vis_row,
                                focus_col: vis_col,
                                dragging: true,
                            });
                        }
                        self.status_msg =
                            "AI Chat focused — drag to copy, wheel/j/k scroll, i ask, c close"
                                .to_string();
                    }
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(mut sel) = self.selection {
                    if sel.dragging {
                        let pane_rect = match sel.pane {
                            SelectionPane::Editor => self.editor_area,
                            SelectionPane::Preview => self.preview_area,
                            SelectionPane::AiChat => self.ai_area,
                        };
                        let inner = inner_rect(pane_rect);
                        if inner.width > 0 && inner.height > 0 {
                            // Auto-scroll when dragging past top/bottom edge of content pane
                            if row < inner.y {
                                match sel.pane {
                                    SelectionPane::Editor => {
                                        self.scroll_y = self.scroll_y.saturating_sub(1);
                                    }
                                    SelectionPane::Preview => {
                                        self.preview_scroll_y =
                                            self.preview_scroll_y.saturating_sub(1);
                                    }
                                    SelectionPane::AiChat => {
                                        self.ai_scroll_y = self.ai_scroll_y.saturating_sub(1);
                                    }
                                }
                            } else if row >= inner.y.saturating_add(inner.height) {
                                match sel.pane {
                                    SelectionPane::Editor => {
                                        let max_y =
                                            self.editor_visual_rows.len().saturating_sub(1) as u16;
                                        self.scroll_y = self.scroll_y.saturating_add(1).min(max_y);
                                    }
                                    SelectionPane::Preview => {
                                        let max_y =
                                            self.preview_visual_rows.len().saturating_sub(1) as u16;
                                        self.preview_scroll_y =
                                            self.preview_scroll_y.saturating_add(1).min(max_y);
                                    }
                                    SelectionPane::AiChat => {
                                        let max_y =
                                            self.ai_visual_rows.len().saturating_sub(1) as u16;
                                        self.ai_scroll_y =
                                            self.ai_scroll_y.saturating_add(1).min(max_y);
                                    }
                                }
                            }
                            let scroll = match sel.pane {
                                SelectionPane::Editor => self.scroll_y as usize,
                                SelectionPane::Preview => self.preview_scroll_y as usize,
                                SelectionPane::AiChat => self.ai_scroll_y as usize,
                            };
                            let clamped_row = row.clamp(
                                inner.y,
                                inner.y.saturating_add(inner.height.saturating_sub(1)),
                            );
                            let clamped_col = col.clamp(
                                inner.x,
                                inner.x.saturating_add(inner.width.saturating_sub(1)),
                            );
                            sel.focus_row = scroll + (clamped_row - inner.y) as usize;
                            sel.focus_col = (clamped_col - inner.x) as usize;
                            self.selection = Some(sel);
                        }
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                if let Some(mut sel) = self.selection {
                    if sel.dragging {
                        sel.dragging = false;
                        if !sel.is_empty() {
                            let rows = match sel.pane {
                                SelectionPane::Editor => &self.editor_visual_rows,
                                SelectionPane::Preview => &self.preview_visual_rows,
                                SelectionPane::AiChat => &self.ai_visual_rows,
                            };
                            let copied = extract_selected_text(rows, sel);
                            if !copied.is_empty() {
                                copy_text_to_clipboard(&copied);
                                let char_count = copied.chars().count();
                                let line_count = copied.lines().count().max(1);
                                self.status_msg = if line_count > 1 {
                                    format!(
                                        "Copied {} lines ({} chars) to clipboard ✓",
                                        line_count, char_count
                                    )
                                } else {
                                    format!("Copied {} chars to clipboard ✓", char_count)
                                };
                                self.selection = Some(sel);
                            } else {
                                self.selection = None;
                            }
                        } else {
                            self.selection = None;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn quick_open_score(q_lower: &str, candidate: &str) -> Option<i32> {
    if q_lower.is_empty() {
        return Some(0);
    }
    if let Some(full) = fuzzy_score_lower(q_lower, candidate) {
        return Some(full);
    }
    // Multi-word support (e.g. "android 进程" or "工作 周报"): every token must match
    let mut tokens = q_lower.split_whitespace();
    let first = tokens.next()?;
    let second = tokens.next()?;
    let mut total = fuzzy_score_lower(first, candidate)? + fuzzy_score_lower(second, candidate)?;
    for tok in tokens {
        total += fuzzy_score_lower(tok, candidate)?;
    }
    Some(total)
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
    execute!(
        stdout,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste
    )
    .map_err(|e| e.to_string())?;
    let term_backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(term_backend).map_err(|e| e.to_string())?;

    let loop_res = run_tui_loop(&mut terminal, &mut app, backend);

    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen
    );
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
        let ev = event::read().map_err(|e| e.to_string())?;
        if let Event::Mouse(mouse) = ev {
            app.handle_mouse(mouse, backend);
            continue;
        }
        // Handle terminal paste & IME multi-char CJK commits cleanly across all input modes!
        if let Event::Paste(pasted) = ev {
            let single_line: String = pasted
                .chars()
                .filter(|c| !matches!(c, '\r' | '\n'))
                .collect();
            match app.input_mode {
                InputMode::QuickOpen => {
                    if !single_line.is_empty() {
                        app.quick_query.push_str(&single_line);
                        app.rebuild_quick_open_items(Some(backend));
                    }
                }
                InputMode::SearchInput
                | InputMode::NewNoteInput
                | InputMode::NewTodoInput
                | InputMode::AiChatInput => {
                    app.prompt_buf.push_str(&single_line);
                }
                InputMode::Edit => match app.vim.mode {
                    VimMode::Insert => {
                        for ch in pasted.chars() {
                            if ch == '\r' {
                                continue;
                            }
                            if ch == '\n' {
                                let _ = app.vim.handle_key_ext("enter", None, false, false, false);
                            } else {
                                let s = ch.to_string();
                                let _ = app.vim.handle_key_ext(
                                    &ch.to_ascii_lowercase().to_string(),
                                    Some(&s),
                                    false,
                                    false,
                                    false,
                                );
                            }
                        }
                        app.ensure_vim_cursor_visible();
                    }
                    VimMode::Command => {
                        app.vim.command_line.push_str(&single_line);
                    }
                    _ => {}
                },
                InputMode::Browse => {}
            }
            continue;
        }
        let Event::Key(key) = ev else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        // Clear post-copy mouse selection highlight on any keypress
        if app.selection.is_some() {
            app.selection = None;
        }

        match app.input_mode {
            InputMode::Edit => app.handle_edit_key(key.code, key.modifiers, backend),
            InputMode::QuickOpen => match key.code {
                KeyCode::Esc => {
                    app.input_mode = InputMode::Browse;
                }
                KeyCode::Enter => {
                    app.execute_quick_open_selected(backend);
                }
                KeyCode::Down => {
                    if !app.quick_items.is_empty() {
                        let cur = app.quick_state.selected().unwrap_or(0);
                        app.quick_state
                            .select(Some((cur + 1).min(app.quick_items.len() - 1)));
                    }
                }
                KeyCode::Up => {
                    if let Some(cur) = app.quick_state.selected() {
                        app.quick_state.select(Some(cur.saturating_sub(1)));
                    }
                }
                KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if !app.quick_items.is_empty() {
                        let cur = app.quick_state.selected().unwrap_or(0);
                        app.quick_state
                            .select(Some((cur + 1).min(app.quick_items.len() - 1)));
                    }
                }
                KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some(cur) = app.quick_state.selected() {
                        app.quick_state.select(Some(cur.saturating_sub(1)));
                    }
                }
                KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.input_mode = InputMode::Browse;
                }
                KeyCode::Backspace => {
                    app.quick_query.pop();
                    app.rebuild_quick_open_items(Some(backend));
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::SUPER) =>
                {
                    app.quick_query.push(c);
                    app.rebuild_quick_open_items(Some(backend));
                }
                _ => {}
            },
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
                                    app.focus_pane = FocusPane::Content;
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
                                        app.focus_pane = FocusPane::Sidebar;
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
                                            app.enter_vim_edit(true);
                                            app.status_msg =
                                                format!("Created {} (VIM INSERT — Esc Normal, Ctrl+S save)", rel);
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
                                            app.focus_pane = FocusPane::Sidebar;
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
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                let alt = key.modifiers.contains(KeyModifiers::ALT);
                let super_mod = key.modifiers.contains(KeyModifiers::SUPER);
                if ctrl && matches!(key.code, KeyCode::Char('s')) {
                    app.save_active_note(backend);
                    continue;
                }
                if (ctrl || super_mod) && matches!(key.code, KeyCode::Char('p') | KeyCode::Char('P')) {
                    app.open_quick_open(backend);
                    continue;
                }
                // Cmd+E / Ctrl+E / Alt+E enters Dual-column Edit mode (from Preview/Browse)
                if (super_mod || ctrl || alt)
                    && matches!(key.code, KeyCode::Char('e') | KeyCode::Char('E'))
                {
                    app.toggle_dual_edit();
                    continue;
                }
                if ctrl && matches!(key.code, KeyCode::Char('h')) {
                    app.focus_pane = FocusPane::Sidebar;
                    continue;
                }
                if ctrl && matches!(key.code, KeyCode::Char('l')) {
                    app.focus_pane = FocusPane::Content;
                    continue;
                }
                match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Char('1') => app.set_view_mode(ContentViewMode::Preview, false),
                    KeyCode::Char('2') => app.set_view_mode(ContentViewMode::Dual, false),
                    KeyCode::Char('3') => app.set_view_mode(ContentViewMode::Edit, false),
                    KeyCode::Tab => {
                        app.focus_pane = match app.focus_pane {
                            FocusPane::Sidebar => FocusPane::Content,
                            FocusPane::Content => FocusPane::Sidebar,
                        };
                    }
                    KeyCode::Right | KeyCode::Char('l') if app.focus_pane == FocusPane::Sidebar => {
                        app.focus_pane = FocusPane::Content;
                    }
                    KeyCode::Left | KeyCode::Char('h') if app.focus_pane == FocusPane::Content => {
                        app.focus_pane = FocusPane::Sidebar;
                    }
                    KeyCode::Down | KeyCode::Char('j') => match app.focus_pane {
                        FocusPane::Sidebar => app.move_selection(1),
                        FocusPane::Content => app.scroll_content(1),
                    },
                    KeyCode::Up | KeyCode::Char('k') => match app.focus_pane {
                        FocusPane::Sidebar => app.move_selection(-1),
                        FocusPane::Content => app.scroll_content(-1),
                    },
                    KeyCode::Char('g') if app.focus_pane == FocusPane::Content => {
                        if app.ai_open {
                            app.ai_scroll_y = 0;
                        } else {
                            app.scroll_y = 0;
                            app.preview_scroll_y = 0;
                        }
                    }
                    KeyCode::Char('G') if app.focus_pane == FocusPane::Content => {
                        if !app.ai_open {
                            app.scroll_y = app.vim.lines.len().saturating_sub(10) as u16;
                            app.preview_scroll_y = app.vim.lines.len().saturating_sub(10) as u16;
                        }
                    }
                    KeyCode::Char('v') => {
                        let next = app.view_mode.cycle();
                        app.set_view_mode(next, false);
                    }
                    KeyCode::Char(' ') => match app.focus_pane {
                        FocusPane::Sidebar => {
                            app.activate_selected(backend);
                            if app.sidebar_mode != SidebarMode::Todos {
                                app.focus_pane = FocusPane::Content;
                            }
                        }
                        FocusPane::Content => {
                            if app.ai_open {
                                app.input_mode = InputMode::AiChatInput;
                                app.prompt_buf.clear();
                            } else if app.view_mode == ContentViewMode::Preview {
                                app.scroll_content(8);
                            } else {
                                app.enter_vim_edit(false);
                            }
                        }
                    },
                    KeyCode::Enter => match app.focus_pane {
                        FocusPane::Sidebar => {
                            app.activate_selected(backend);
                            if app.sidebar_mode != SidebarMode::Todos {
                                app.focus_pane = FocusPane::Content;
                            }
                        }
                        FocusPane::Content => {
                            if app.ai_open {
                                app.input_mode = InputMode::AiChatInput;
                                app.prompt_buf.clear();
                            } else if app.view_mode == ContentViewMode::Preview {
                                app.status_msg =
                                    "Preview mode — press Cmd+E / Ctrl+E to enter Dual Edit (1:Preview 2:Dual 3:Edit)"
                                        .to_string();
                            } else {
                                app.enter_vim_edit(false);
                            }
                        }
                    },
                    KeyCode::Char('J') | KeyCode::PageDown => app.scroll_content(8),
                    KeyCode::Char('K') | KeyCode::PageUp => app.scroll_content(-8),
                    KeyCode::Char('c') => {
                        app.ai_open = !app.ai_open;
                        if app.ai_open {
                            app.focus_pane = FocusPane::Content;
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
                    KeyCode::Char('e') => {
                        if app.ai_open {
                            app.input_mode = InputMode::AiChatInput;
                            app.prompt_buf.clear();
                        } else {
                            app.enter_vim_edit(false);
                        }
                    }
                    KeyCode::Char('i') => {
                        if app.ai_open {
                            app.input_mode = InputMode::AiChatInput;
                            app.prompt_buf.clear();
                        } else {
                            app.enter_vim_edit(true);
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
                        app.focus_pane = FocusPane::Sidebar;
                        app.clamp_selection();
                    }
                    KeyCode::Char('t') => {
                        app.refresh_tabs_and_todos(backend);
                        app.sidebar_mode = SidebarMode::Tabs;
                        app.focus_pane = FocusPane::Sidebar;
                        app.clamp_selection();
                    }
                    KeyCode::Char('T') => {
                        app.refresh_tabs_and_todos(backend);
                        app.sidebar_mode = SidebarMode::Todos;
                        app.focus_pane = FocusPane::Sidebar;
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

    // 1. Top header bar — adaptive colors readable on BOTH light and dark terminal backgrounds!
    let (mode_label, mode_bg, mode_fg) = match app.input_mode {
        InputMode::Browse => (" BROWSE ", Color::Blue, Color::White),
        InputMode::Edit => match app.vim.mode {
            VimMode::Normal => (" VIM NORMAL ", Color::Blue, Color::White),
            VimMode::Insert => (" VIM INSERT ", Color::Green, Color::Black),
            VimMode::Visual => (" VIM VISUAL ", Color::Magenta, Color::White),
            VimMode::Command => (" VIM CMD ", Color::Yellow, Color::Black),
        },
        InputMode::QuickOpen => (" GOTO (^P) ", Color::Magenta, Color::White),
        InputMode::SearchInput => (" SEARCH ", Color::Yellow, Color::Black),
        InputMode::NewNoteInput => (" NEW NOTE ", Color::Magenta, Color::White),
        InputMode::NewTodoInput => (" NEW TODO ", Color::Blue, Color::White),
        InputMode::AiChatInput => (" AI CHAT ", Color::Magenta, Color::White),
    };
    let dirty_mark = if app.vim.dirty { " [modified]" } else { "" };
    let pill_style = |active: bool| {
        if active {
            Style::default()
                .fg(Color::White)
                .bg(Color::Blue)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().add_modifier(Modifier::DIM)
        }
    };
    let p_lbl = " 1:Preview ";
    let d_lbl = " 2:Dual ";
    let e_lbl = " 3:Edit ";
    let x0 = chunks[0].x;
    let y0 = chunks[0].y;
    let mut cursor_x = x0 + mode_label.len() as u16 + 1;
    app.btn_preview_area = Rect::new(cursor_x, y0, p_lbl.len() as u16, 1);
    cursor_x += p_lbl.len() as u16 + 1;
    app.btn_dual_area = Rect::new(cursor_x, y0, d_lbl.len() as u16, 1);
    cursor_x += d_lbl.len() as u16 + 1;
    app.btn_edit_area = Rect::new(cursor_x, y0, e_lbl.len() as u16, 1);

    let mut top_spans = vec![
        Span::styled(
            mode_label,
            Style::default()
                .fg(mode_fg)
                .bg(mode_bg)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(p_lbl, pill_style(!app.ai_open && app.view_mode == ContentViewMode::Preview)),
        Span::raw(" "),
        Span::styled(d_lbl, pill_style(!app.ai_open && app.view_mode == ContentViewMode::Dual)),
        Span::raw(" "),
        Span::styled(e_lbl, pill_style(!app.ai_open && app.view_mode == ContentViewMode::Edit)),
        Span::raw("  "),
        Span::styled(
            &app.connection_title,
            Style::default()
                .fg(Color::Reset)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            dirty_mark,
            Style::default()
                .fg(Color::Red)
                .add_modifier(Modifier::BOLD),
        ),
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
    f.render_widget(Paragraph::new(Line::from(top_spans)), chunks[0]);

    // 2. Main split: Sidebar (30%) | Editor/Viewer/AI (70%)
    let body = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(30), Constraint::Percentage(70)])
        .split(chunks[1]);
    app.sidebar_area = body[0];
    app.content_area = body[1];

    let sb_focused =
        app.focus_pane == FocusPane::Sidebar && app.input_mode != InputMode::QuickOpen;
    let content_focused =
        app.focus_pane == FocusPane::Content && app.input_mode != InputMode::QuickOpen;
    let active_border = Style::default()
        .fg(Color::Blue)
        .add_modifier(Modifier::BOLD);
    let inactive_border = Style::default().add_modifier(Modifier::DIM);

    let (sb_title, items): (String, Vec<ListItem>) = match app.sidebar_mode {
        SidebarMode::Files => (
            format!(
                " {}Files ({}) [f] ",
                if sb_focused { "● " } else { "" },
                app.files.len()
            ),
            app.files
                .iter()
                .map(|p| ListItem::new(Line::from(Span::styled(p.as_str(), Style::default().fg(Color::Reset)))))
                .collect(),
        ),
        SidebarMode::Tabs => (
            format!(
                " {}Tabs ({}) [t] ",
                if sb_focused { "● " } else { "" },
                app.open_tabs.len()
            ),
            app.open_tabs
                .iter()
                .map(|p| ListItem::new(Line::from(Span::styled(p.as_str(), Style::default().fg(Color::Reset)))))
                .collect(),
        ),
        SidebarMode::Search => (
            format!(
                " {}Search ({}) [/] ",
                if sb_focused { "● " } else { "" },
                app.search_results.len()
            ),
            app.search_results
                .iter()
                .map(|(rel, ln, txt)| {
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            format!("{}:{} ", rel, ln),
                            Style::default().fg(Color::Blue).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(txt.as_str(), Style::default().fg(Color::Reset)),
                    ]))
                })
                .collect(),
        ),
        SidebarMode::Todos => (
            format!(
                " {}Todos ({}) [T] ",
                if sb_focused { "● " } else { "" },
                app.todos.len()
            ),
            app.todos
                .iter()
                .map(|t| {
                    let prefix = if t.done { "[x] " } else { "[ ] " };
                    let style = if t.done {
                        Style::default().add_modifier(Modifier::DIM | Modifier::CROSSED_OUT)
                    } else {
                        Style::default().fg(Color::Reset)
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
                .border_style(if sb_focused {
                    active_border
                } else {
                    inactive_border
                }),
        )
        .highlight_style(
            Style::default()
                .bg(Color::Blue)
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▸ ");
    f.render_stateful_widget(sidebar, body[0], &mut app.list_state);

    // Right pane: AI Chat (`c`) OR Dual / Preview / Edit Markdown workspace!
    if app.ai_open {
        app.editor_area = Rect::default();
        app.preview_area = Rect::default();
        app.ai_area = body[1];
        app.editor_visual_rows.clear();
        app.preview_visual_rows.clear();
        let model_disp = if app.ai_model.is_empty() {
            "default"
        } else {
            app.ai_model.as_str()
        };
        let ai_title = format!(
            " {}✨ AI Chat ({}) · {} session(s) [i:Ask N:New H:Hist x:Tools c:Close] ",
            if content_focused { "● " } else { "" },
            model_disp,
            app.ai_sessions.len()
        );
        let max_w = body[1].width.saturating_sub(2) as usize;
        let mut chat_lines: Vec<Line<'static>> = Vec::new();
        if app.ai_messages.is_empty() {
            chat_lines.push(Line::from(Span::styled(
                "Press 'i' to ask AI to search, read, summarize, or edit notes in your vault.",
                Style::default().add_modifier(Modifier::DIM),
            )));
            chat_lines.push(Line::from(Span::styled(
                "Sessions auto-save as JSONL in .mid/chats/.",
                Style::default().add_modifier(Modifier::DIM),
            )));
        } else {
            for msg in &app.ai_messages {
                if msg.role == AiRole::User {
                    chat_lines.push(Line::from(Span::styled(
                        "▸ You:",
                        Style::default()
                            .fg(Color::Blue)
                            .add_modifier(Modifier::BOLD),
                    )));
                    for l in msg.content.lines() {
                        chat_lines.push(Line::from(Span::styled(
                            format!("  {}", l),
                            Style::default().fg(Color::Reset),
                        )));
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
                                    Style::default().add_modifier(Modifier::DIM),
                                )));
                            }
                        } else {
                            chat_lines.push(Line::from(Span::styled(
                                format!(
                                    "  [⚡ {} tool call(s) — press x to expand]",
                                    msg.tool_trace.len()
                                ),
                                Style::default().add_modifier(Modifier::DIM),
                            )));
                        }
                    }
                    chat_lines.extend(render_markdown_to_tui_lines(
                        &msg.content,
                        max_w.saturating_sub(2),
                    ));
                }
                chat_lines.push(Line::from(""));
            }
        }
        let (mut wrapped_ai, ai_rows) = wrap_styled_lines(chat_lines, max_w, 0);
        if let Some(sel) = app.selection {
            apply_selection_highlight(&mut wrapped_ai, sel, SelectionPane::AiChat, 0);
        }
        app.ai_visual_rows = ai_rows;
        let chat_widget = Paragraph::new(wrapped_ai)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(ai_title)
                    .border_style(if content_focused {
                        Style::default()
                            .fg(Color::Magenta)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        inactive_border
                    }),
            )
            .scroll((app.ai_scroll_y, 0));
        f.render_widget(chat_widget, body[1]);
    } else {
        app.ai_area = Rect::default();
        app.ai_visual_rows.clear();
        let is_editing = app.input_mode == InputMode::Edit;
        let (ed_rect, pv_rect) = match app.view_mode {
            ContentViewMode::Edit => (body[1], Rect::default()),
            ContentViewMode::Preview => (Rect::default(), body[1]),
            ContentViewMode::Dual => {
                let split = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .split(body[1]);
                (split[0], split[1])
            }
        };
        app.editor_area = ed_rect;
        app.preview_area = pv_rect;

        if ed_rect.width > 0 {
            let note_title = app
                .active_note
                .as_deref()
                .map(|p| {
                    format!(
                        " {}{}{} [Ln {}, Col {}] ",
                        if content_focused { "● " } else { "" },
                        p,
                        if app.vim.dirty { " •" } else { "" },
                        app.vim.row + 1,
                        app.vim.col + 1
                    )
                })
                .unwrap_or_else(|| " MiD Editor ".to_string());

            let styled_lines: Vec<Line<'static>> = app
                .vim
                .lines
                .iter()
                .enumerate()
                .map(|(idx, line)| {
                    let is_cur = (is_editing || content_focused) && idx == app.vim.row;
                    let is_vis = is_editing && app.vim.is_line_visually_selected(idx);
                    let num = Span::styled(
                        format!("{:>4} ", idx + 1),
                        if is_cur {
                            Style::default()
                                .fg(Color::Blue)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().add_modifier(Modifier::DIM)
                        },
                    );
                    let trimmed = line.trim_start();
                    let mut text_style = if trimmed.starts_with('#') {
                        Style::default()
                            .fg(Color::Blue)
                            .add_modifier(Modifier::BOLD)
                    } else if trimmed.starts_with('>') {
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::ITALIC)
                    } else if trimmed.starts_with("```") || trimmed.starts_with("$$") {
                        Style::default().fg(Color::Magenta)
                    } else if trimmed.starts_with("- [x]") || trimmed.starts_with("- [X]") {
                        Style::default().add_modifier(Modifier::DIM | Modifier::CROSSED_OUT)
                    } else {
                        Style::default().fg(Color::Reset)
                    };
                    if is_vis {
                        text_style = Style::default().bg(Color::Blue).fg(Color::White);
                    }

                    if is_editing && idx == app.vim.row {
                        let b = char_to_byte_idx(line, app.vim.col);
                        let before = &line[..b];
                        let mut chars = line[b..].chars();
                        let ch = chars
                            .next()
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| " ".to_string());
                        let after = chars.as_str();
                        let cursor_style = match app.vim.mode {
                            VimMode::Insert => Style::default().fg(Color::Black).bg(Color::Green),
                            _ => Style::default().add_modifier(Modifier::REVERSED),
                        };
                        Line::from(vec![
                            num,
                            Span::styled(before.to_string(), text_style),
                            Span::styled(ch, cursor_style),
                            Span::styled(after.to_string(), text_style),
                        ])
                    } else {
                        Line::from(vec![num, Span::styled(line.clone(), text_style)])
                    }
                })
                .collect();

            let ed_inner_w = ed_rect.width.saturating_sub(2) as usize;
            let (mut wrapped_ed, ed_rows) = wrap_styled_lines(styled_lines, ed_inner_w, 5);
            if let Some(sel) = app.selection {
                apply_selection_highlight(&mut wrapped_ed, sel, SelectionPane::Editor, 5);
            }
            app.editor_visual_rows = ed_rows;

            let editor_border = if is_editing {
                match app.vim.mode {
                    VimMode::Insert => Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                    VimMode::Visual => Style::default()
                        .fg(Color::Magenta)
                        .add_modifier(Modifier::BOLD),
                    _ => active_border,
                }
            } else if content_focused {
                active_border
            } else {
                inactive_border
            };

            let editor = Paragraph::new(wrapped_ed)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(note_title)
                        .border_style(editor_border),
                )
                .scroll((app.scroll_y, 0));
            f.render_widget(editor, ed_rect);
        } else {
            app.editor_visual_rows.clear();
        }

        if pv_rect.width > 0 {
            let preview_title = match app.view_mode {
                ContentViewMode::Preview => app
                    .active_note
                    .as_deref()
                    .map(|p| {
                        format!(
                            " {}Preview: {}{} [drag:Copy · ^E/⌘E:Dual] ",
                            if content_focused { "● " } else { "" },
                            p,
                            if app.vim.dirty { " •" } else { "" }
                        )
                    })
                    .unwrap_or_else(|| " Markdown Preview ".to_string()),
                _ => " Preview [drag:Copy] ".to_string(),
            };
            let raw_doc = app.vim.to_text();
            let pv_inner_w = pv_rect.width.saturating_sub(2) as usize;
            let pv_lines = render_markdown_to_tui_lines(
                &raw_doc,
                pv_inner_w.saturating_sub(1),
            );
            let (mut wrapped_pv, pv_rows) = wrap_styled_lines(pv_lines, pv_inner_w, 0);
            if let Some(sel) = app.selection {
                apply_selection_highlight(&mut wrapped_pv, sel, SelectionPane::Preview, 0);
            }
            app.preview_visual_rows = pv_rows;
            let pv_border = if content_focused && app.view_mode == ContentViewMode::Preview {
                active_border
            } else {
                inactive_border
            };
            let preview = Paragraph::new(wrapped_pv)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(preview_title)
                        .border_style(pv_border),
                )
                .scroll((app.preview_scroll_y, 0));
            f.render_widget(preview, pv_rect);
        } else {
            app.preview_visual_rows.clear();
        }
    }

    // 3. Bottom status / prompt / Vim command bar
    let footer_text = match app.input_mode {
        InputMode::Edit if app.vim.mode == VimMode::Command => Line::from(vec![
            Span::styled(
                format!(" :{}█", app.vim.command_line),
                Style::default()
                    .fg(Color::Reset)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  (Enter run :w / :q / :wq · Esc cancel)",
                Style::default().add_modifier(Modifier::DIM),
            ),
        ]),
        InputMode::SearchInput => Line::from(vec![
            Span::styled(
                " / Full-text Search: ",
                Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}█", app.prompt_buf),
                Style::default().fg(Color::Reset),
            ),
        ]),
        InputMode::NewNoteInput => Line::from(vec![
            Span::styled(
                " + New note path: ",
                Style::default()
                    .fg(Color::Magenta)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}█", app.prompt_buf),
                Style::default().fg(Color::Reset),
            ),
        ]),
        InputMode::NewTodoInput => Line::from(vec![
            Span::styled(
                " + New todo: ",
                Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}█", app.prompt_buf),
                Style::default().fg(Color::Reset),
            ),
        ]),
        InputMode::AiChatInput => Line::from(vec![
            Span::styled(
                " ✨ Ask AI: ",
                Style::default()
                    .fg(Color::Magenta)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}█", app.prompt_buf),
                Style::default().fg(Color::Reset),
            ),
        ]),
        _ => Line::from(vec![
            Span::styled(
                format!(" {} ", app.status_msg),
                Style::default()
                    .fg(Color::Reset)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                " | ^P:Goto  ^E/⌘E:DualEdit  1:Preview 2:Dual 3:Edit  v:Cycle  /:Search  c:AI  q:Quit",
                Style::default().add_modifier(Modifier::DIM),
            ),
        ]),
    };
    f.render_widget(Paragraph::new(footer_text), chunks[2]);

    // 4. Centered Floating Quick Open / Goto Anything Modal (`Ctrl+P`)
    if app.input_mode == InputMode::QuickOpen {
        let area = centered_rect(72, 68, f.area());
        app.quick_area = Some(area);
        f.render_widget(Clear, area);

        let outer = Block::default()
            .borders(Borders::ALL)
            .title(format!(
                " Quick Open / Goto Anything ({}) — type title, >action, @todo ",
                app.quick_items.len()
            ))
            .border_style(active_border);
        let inner = outer.inner(area);
        f.render_widget(outer, area);

        let modal_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(3),
            ])
            .split(inner);

        let prompt_line = Line::from(vec![
            Span::styled(
                " > ",
                Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{}█", app.quick_query),
                Style::default()
                    .fg(Color::Reset)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(Paragraph::new(prompt_line), modal_chunks[0]);

        let divider = "─".repeat(modal_chunks[1].width as usize);
        f.render_widget(
            Paragraph::new(Span::styled(divider, Style::default().add_modifier(Modifier::DIM))),
            modal_chunks[1],
        );

        let q_items: Vec<ListItem> = app
            .quick_items
            .iter()
            .map(|it| {
                let badge_col = match it.badge {
                    "Tab" => Color::Green,
                    "Action" => Color::Magenta,
                    "Match" => Color::Green,
                    "Task" | "Todo" => Color::Yellow,
                    _ => Color::Blue,
                };
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("[{:>6}] ", it.badge),
                        Style::default().fg(badge_col).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(it.label.as_str(), Style::default().fg(Color::Reset)),
                ]))
            })
            .collect();

        let q_list = List::new(q_items)
            .highlight_style(
                Style::default()
                    .bg(Color::Blue)
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▸ ");
        f.render_stateful_widget(q_list, modal_chunks[2], &mut app.quick_state);
    } else {
        app.quick_area = None;
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let vert = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vert[1])[1]
}

/// Render Markdown (with YAML frontmatter, rich inline typography, Unicode box-drawing tables,
/// framed code blocks, math, and nested fenced tables) into adaptive light/dark Ratatui `Line`s.
fn render_markdown_to_tui_lines(raw: &str, max_width: usize) -> Vec<Line<'static>> {
    let rule_w = max_width.clamp(16, 72);
    let mut out: Vec<Line<'static>> = Vec::new();

    let (fm_opt, body) = split_frontmatter(raw);
    if let Some(fm) = fm_opt {
        if !fm.fields.is_empty() {
            out.push(Line::from(Span::styled(
                format!("╭─ Properties {}", "─".repeat(rule_w.saturating_sub(14))),
                Style::default().add_modifier(Modifier::DIM),
            )));
            for f in &fm.fields {
                let val_str = match &f.value {
                    YamlDisplayValue::Scalar(s) => s.clone(),
                    YamlDisplayValue::List(vs) => vs.join(", "),
                };
                out.push(Line::from(vec![
                    Span::styled("│ ", Style::default().add_modifier(Modifier::DIM)),
                    Span::styled(
                        format!("{}: ", f.key),
                        Style::default()
                            .fg(Color::Blue)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(val_str, Style::default().fg(Color::Reset)),
                ]));
            }
            out.push(Line::from(Span::styled(
                format!("╰{}", "─".repeat(rule_w.saturating_sub(1))),
                Style::default().add_modifier(Modifier::DIM),
            )));
            out.push(Line::from(""));
        }
    }

    let blocks = parse_markdown_blocks(body);
    append_tui_md_blocks(&mut out, &blocks, rule_w, true);
    if out.is_empty() {
        out.push(Line::from(Span::styled(
            "(empty note)",
            Style::default().add_modifier(Modifier::DIM),
        )));
    }
    out
}

fn append_tui_md_blocks(
    out: &mut Vec<Line<'static>>,
    blocks: &[MdBlock],
    rule_w: usize,
    allow_nested_fenced_table: bool,
) {
    for block in blocks {
        match block {
            MdBlock::Heading { level, text } => {
                let prefix = match level {
                    1 => "",
                    2 => "",
                    3 => "▪ ",
                    _ => "· ",
                };
                let color = if *level <= 2 { Color::Blue } else { Color::Magenta };
                out.push(Line::from(Span::styled(
                    format!("{}{}", prefix, text),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                )));
                if *level == 1 {
                    let uw = tui_display_width(text).clamp(6, rule_w);
                    out.push(Line::from(Span::styled(
                        "═".repeat(uw),
                        Style::default().fg(Color::Blue).add_modifier(Modifier::DIM),
                    )));
                } else if *level == 2 {
                    let uw = tui_display_width(text).clamp(6, rule_w);
                    out.push(Line::from(Span::styled(
                        "─".repeat(uw),
                        Style::default().add_modifier(Modifier::DIM),
                    )));
                }
                out.push(Line::from(""));
            }
            MdBlock::Paragraph(inlines) => {
                out.push(Line::from(render_tui_inlines(inlines, false)));
                out.push(Line::from(""));
            }
            MdBlock::ListItem {
                depth,
                ordered,
                checked,
                inlines,
                ..
            } => {
                let indent = "  ".repeat(*depth);
                let (bullet, bullet_style, strike) = if let Some(done) = checked {
                    if *done {
                        (
                            "☑ ".to_string(),
                            Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
                            true,
                        )
                    } else {
                        ("☐ ".to_string(), Style::default().fg(Color::Blue), false)
                    }
                } else if let Some(n) = ordered {
                    (
                        format!("{}. ", n),
                        Style::default().fg(Color::Blue).add_modifier(Modifier::BOLD),
                        false,
                    )
                } else {
                    ("• ".to_string(), Style::default().fg(Color::Blue), false)
                };
                let mut spans = vec![Span::raw(indent), Span::styled(bullet, bullet_style)];
                spans.extend(render_tui_inlines(inlines, strike));
                out.push(Line::from(spans));
            }
            MdBlock::BlockQuote(text) => {
                for l in text.lines() {
                    out.push(Line::from(vec![
                        Span::styled("│ ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                        Span::styled(
                            l.to_string(),
                            Style::default().fg(Color::Green).add_modifier(Modifier::ITALIC),
                        ),
                    ]));
                }
                out.push(Line::from(""));
            }
            MdBlock::CodeBlock { language, code } => {
                if allow_nested_fenced_table {
                    if let Some(nested) = extract_nested_markdown_blocks_if_table(language, code) {
                        append_tui_md_blocks(out, &nested, rule_w, false);
                        continue;
                    }
                }
                let lang = if language.trim().is_empty() {
                    "code"
                } else {
                    language.trim()
                };
                let hdr_fill = rule_w.saturating_sub(lang.len() + 5).max(4);
                out.push(Line::from(Span::styled(
                    format!("╭─ {} {}", lang, "─".repeat(hdr_fill)),
                    Style::default().fg(Color::Magenta).add_modifier(Modifier::DIM),
                )));
                for l in code.lines() {
                    out.push(Line::from(vec![
                        Span::styled("│ ", Style::default().fg(Color::Magenta).add_modifier(Modifier::DIM)),
                        Span::styled(l.to_string(), Style::default().fg(Color::Reset)),
                    ]));
                }
                out.push(Line::from(Span::styled(
                    format!("╰{}", "─".repeat(rule_w.saturating_sub(1).max(6))),
                    Style::default().fg(Color::Magenta).add_modifier(Modifier::DIM),
                )));
                out.push(Line::from(""));
            }
            MdBlock::MathBlock(tex) => {
                out.push(Line::from(Span::styled(
                    format!("╭─ math {}", "─".repeat(rule_w.saturating_sub(8).max(4))),
                    Style::default().fg(Color::Blue).add_modifier(Modifier::DIM),
                )));
                for l in pretty_math_text(tex).lines() {
                    out.push(Line::from(vec![
                        Span::styled("│ ", Style::default().fg(Color::Blue).add_modifier(Modifier::DIM)),
                        Span::styled(
                            l.to_string(),
                            Style::default().fg(Color::Blue).add_modifier(Modifier::ITALIC),
                        ),
                    ]));
                }
                out.push(Line::from(Span::styled(
                    format!("╰{}", "─".repeat(rule_w.saturating_sub(1).max(6))),
                    Style::default().fg(Color::Blue).add_modifier(Modifier::DIM),
                )));
                out.push(Line::from(""));
            }
            MdBlock::Table { headers, rows } => {
                render_tui_table(out, headers, rows);
                out.push(Line::from(""));
            }
            MdBlock::ThematicBreak => {
                out.push(Line::from(Span::styled(
                    "─".repeat(rule_w),
                    Style::default().add_modifier(Modifier::DIM),
                )));
                out.push(Line::from(""));
            }
            MdBlock::Image { alt, path } => {
                let lbl = if alt.is_empty() {
                    format!("🖼 [Image] ({})", path)
                } else {
                    format!("🖼 [{}] ({})", alt, path)
                };
                out.push(Line::from(Span::styled(
                    lbl,
                    Style::default().fg(Color::Magenta).add_modifier(Modifier::ITALIC),
                )));
                out.push(Line::from(""));
            }
        }
    }
}

fn render_tui_inlines(inlines: &[MdInline], strike_all: bool) -> Vec<Span<'static>> {
    let mut spans = Vec::with_capacity(inlines.len());
    let base = if strike_all {
        Style::default().add_modifier(Modifier::DIM | Modifier::CROSSED_OUT)
    } else {
        Style::default().fg(Color::Reset)
    };
    for inline in inlines {
        match inline {
            MdInline::Text(s) => spans.push(Span::styled(s.clone(), base)),
            MdInline::Strong(s) => {
                spans.push(Span::styled(s.clone(), base.add_modifier(Modifier::BOLD)))
            }
            MdInline::Emphasis(s) => {
                spans.push(Span::styled(s.clone(), base.add_modifier(Modifier::ITALIC)))
            }
            MdInline::Strikethrough(s) => spans.push(Span::styled(
                s.clone(),
                Style::default().add_modifier(Modifier::DIM | Modifier::CROSSED_OUT),
            )),
            MdInline::Code(s) => spans.push(Span::styled(
                format!(" {} ", s),
                Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            )),
            MdInline::Math(tex) => spans.push(Span::styled(
                pretty_math_text(tex),
                Style::default().fg(Color::Blue).add_modifier(Modifier::ITALIC),
            )),
            MdInline::Link { text, .. } => spans.push(Span::styled(
                text.clone(),
                Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::UNDERLINED),
            )),
            MdInline::WikiLink { target, alias } => spans.push(Span::styled(
                if alias.is_empty() {
                    format!("[[{}]]", target)
                } else {
                    alias.clone()
                },
                Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::BOLD),
            )),
            MdInline::Tag(tag) => spans.push(Span::styled(
                tag.clone(),
                Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
            )),
        }
    }
    spans
}

fn char_tui_width(c: char) -> usize {
    let cp = c as u32;
    // CJK Unified Ideographs, Hiragana/Katakana, Hangul, Fullwidth punctuation, Emoji
    if (0x1100..=0x115F).contains(&cp)
        || (0x2E80..=0xA4CF).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE10..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0x1F300..=0x1FAFF).contains(&cp)
        || (0x20000..=0x2FFFD).contains(&cp)
    {
        2
    } else {
        1
    }
}

fn tui_display_width(s: &str) -> usize {
    s.chars().map(char_tui_width).sum()
}

/// Wrap styled Ratatui lines to exact display column width `max_width`, returning both the wrapped
/// visual `Line`s (rendered without Ratatui's `.wrap`) and matching `VisualRowInfo` metadata so
/// mouse drag-to-select & copy-on-select align cell-for-cell (including CJK wide chars & gutters).
fn wrap_styled_lines(
    lines: Vec<Line<'static>>,
    max_width: usize,
    gutter_cols: usize,
) -> (Vec<Line<'static>>, Vec<VisualRowInfo>) {
    let limit = max_width.max(gutter_cols + 4);
    let mut out_lines: Vec<Line<'static>> = Vec::with_capacity(lines.len());
    let mut out_info: Vec<VisualRowInfo> = Vec::with_capacity(lines.len());

    for (logical_row, line) in lines.into_iter().enumerate() {
        let mut cur_spans: Vec<Span<'static>> = Vec::new();
        let mut cur_plain = String::new();
        let mut cur_w = 0usize;
        let mut is_cont = false;

        let flush_row = |cur_spans: &mut Vec<Span<'static>>,
                         cur_plain: &mut String,
                         out_lines: &mut Vec<Line<'static>>,
                         out_info: &mut Vec<VisualRowInfo>,
                         is_cont: bool| {
            out_lines.push(Line::from(std::mem::take(cur_spans)));
            out_info.push(VisualRowInfo {
                plain: std::mem::take(cur_plain),
                gutter_cols,
                logical_row,
                soft_wrapped: is_cont,
            });
        };

        let mut total_chars = 0usize;
        for span in line.spans {
            let style = span.style;
            let mut seg = String::new();
            for ch in span.content.chars() {
                total_chars += 1;
                let w = char_tui_width(ch);
                if cur_w + w > limit && cur_w > gutter_cols {
                    if !seg.is_empty() {
                        cur_spans.push(Span::styled(std::mem::take(&mut seg), style));
                    }
                    flush_row(&mut cur_spans, &mut cur_plain, &mut out_lines, &mut out_info, is_cont);
                    is_cont = true;
                    cur_w = gutter_cols;
                    if gutter_cols > 0 {
                        cur_spans.push(Span::raw(" ".repeat(gutter_cols)));
                    }
                }
                if cur_w >= gutter_cols {
                    cur_plain.push(ch);
                }
                seg.push(ch);
                cur_w += w;
            }
            if !seg.is_empty() {
                cur_spans.push(Span::styled(seg, style));
            }
        }

        if total_chars == 0 || !cur_spans.is_empty() || !cur_plain.is_empty() {
            flush_row(&mut cur_spans, &mut cur_plain, &mut out_lines, &mut out_info, is_cont);
        }
    }

    (out_lines, out_info)
}

/// Overlay live drag-selection highlight directly onto wrapped Ratatui lines by display column.
fn apply_selection_highlight(
    lines: &mut [Line<'static>],
    sel: TextSelection,
    pane: SelectionPane,
    gutter_cols: usize,
) {
    if sel.pane != pane || sel.is_empty() || lines.is_empty() {
        return;
    }
    let ((r0, c0), (r1, c1)) = sel.ordered();
    let max_row = lines.len() - 1;
    let hl_style = Style::default().bg(Color::Blue).fg(Color::White);

    for r in r0..=r1.min(max_row) {
        let (sel_start, sel_end) = if r0 == r1 {
            (c0.max(gutter_cols), c1.saturating_add(1).max(gutter_cols))
        } else if r == r0 {
            (c0.max(gutter_cols), usize::MAX)
        } else if r == r1 {
            (gutter_cols, c1.saturating_add(1).max(gutter_cols))
        } else {
            (gutter_cols, usize::MAX)
        };
        if sel_start >= sel_end {
            continue;
        }
        let orig_spans = std::mem::take(&mut lines[r].spans);
        let mut new_spans: Vec<Span<'static>> = Vec::with_capacity(orig_spans.len() + 2);
        let mut col = 0usize;
        for span in orig_spans {
            let base_style = span.style;
            let mut cur_buf = String::new();
            let mut cur_hl = false;
            let mut first = true;
            for ch in span.content.chars() {
                let w = char_tui_width(ch);
                let ch_start = col;
                let ch_end = col + w;
                let in_sel = ch_end > sel_start && ch_start < sel_end;
                if first {
                    cur_hl = in_sel;
                    first = false;
                } else if in_sel != cur_hl {
                    let st = if cur_hl { hl_style } else { base_style };
                    new_spans.push(Span::styled(std::mem::take(&mut cur_buf), st));
                    cur_hl = in_sel;
                }
                cur_buf.push(ch);
                col = ch_end;
            }
            if !cur_buf.is_empty() {
                let st = if cur_hl { hl_style } else { base_style };
                new_spans.push(Span::styled(cur_buf, st));
            }
        }
        lines[r].spans = new_spans;
    }
}

fn slice_by_display_cols(s: &str, start_col: usize, end_col: usize) -> String {
    if start_col >= end_col {
        return String::new();
    }
    let mut out = String::new();
    let mut col = 0usize;
    for ch in s.chars() {
        let w = char_tui_width(ch);
        let ch_start = col;
        let ch_end = col + w;
        if ch_end > start_col && ch_start < end_col {
            out.push(ch);
        }
        col = ch_end;
        if col >= end_col {
            break;
        }
    }
    out
}

/// Extract the exact selected text across wrapped visual rows (skipping Editor line-number gutters
/// and joining soft-wrapped continuation rows cleanly without bogus line breaks).
fn extract_selected_text(rows: &[VisualRowInfo], sel: TextSelection) -> String {
    if sel.is_empty() || rows.is_empty() {
        return String::new();
    }
    let ((r0, c0), (r1, c1)) = sel.ordered();
    let last = r1.min(rows.len() - 1);
    let mut out = String::new();
    for r in r0..=last {
        let info = &rows[r];
        let g = info.gutter_cols;
        let (s_col, e_col) = if r0 == r1 {
            (c0.saturating_sub(g), c1.saturating_add(1).saturating_sub(g))
        } else if r == r0 {
            (c0.saturating_sub(g), usize::MAX)
        } else if r == r1 {
            (0, c1.saturating_add(1).saturating_sub(g))
        } else {
            (0, usize::MAX)
        };
        let piece = slice_by_display_cols(&info.plain, s_col, e_col);
        if r > r0 && !info.soft_wrapped {
            out.push('\n');
        }
        let next_is_soft = rows.get(r + 1).is_some_and(|n| n.soft_wrapped);
        if r < last && !next_is_soft {
            out.push_str(piece.trim_end());
        } else {
            out.push_str(&piece);
        }
    }
    out
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn pipe_to_cmd(program: &str, args: &[&str], text: &str) -> bool {
    if let Ok(mut child) = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = io::Write::write_all(&mut stdin, text.as_bytes());
        }
        return child.wait().map(|s| s.success()).unwrap_or(false);
    }
    false
}

/// Copy selected text to the user's clipboard using OSC 52 (works natively over SSH into Ghostty,
/// iTerm2, Sheprd, WezTerm, Kitty, Alacritty, Windows Terminal, VSCode, etc.), plus tmux & local OS fallback.
fn copy_text_to_clipboard(text: &str) {
    if text.is_empty() {
        return;
    }
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let mut stdout = io::stdout();
    let _ = io::Write::write_all(&mut stdout, format!("\x1b]52;c;{}\x07", b64).as_bytes());
    let _ = io::Write::flush(&mut stdout);

    if std::env::var_os("TMUX").is_some() {
        let _ = pipe_to_cmd("tmux", &["load-buffer", "-w", "-"], text);
    }

    #[cfg(target_os = "macos")]
    {
        let _ = pipe_to_cmd("pbcopy", &[], text);
    }
    #[cfg(target_os = "windows")]
    {
        let _ = pipe_to_cmd("clip", &[], text);
    }
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let _ = pipe_to_cmd("wl-copy", &[], text);
        } else if std::env::var_os("DISPLAY").is_some() {
            if !pipe_to_cmd("xsel", &["--clipboard", "--input"], text) {
                let _ = pipe_to_cmd("xclip", &["-selection", "clipboard"], text);
            }
        }
    }
}

fn pad_cell(s: &str, width: usize) -> String {
    let w = tui_display_width(s);
    if w >= width {
        s.to_string()
    } else {
        format!("{}{}", s, " ".repeat(width - w))
    }
}

fn render_tui_table(out: &mut Vec<Line<'static>>, headers: &[String], rows: &[Vec<String>]) {
    let cols = headers
        .len()
        .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
    if cols == 0 {
        return;
    }
    let mut widths = vec![3usize; cols];
    for (ci, h) in headers.iter().enumerate() {
        widths[ci] = widths[ci].max(tui_display_width(h));
    }
    for row in rows {
        for (ci, cell) in row.iter().enumerate() {
            if ci < cols {
                widths[ci] = widths[ci].max(tui_display_width(cell));
            }
        }
    }

    let border_style = Style::default().add_modifier(Modifier::DIM);
    let make_rule = |l: &str, m: &str, r: &str| {
        let segs: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
        Line::from(Span::styled(format!("{}{}{}", l, segs.join(m), r), border_style))
    };

    out.push(make_rule("┌", "┬", "┐"));
    if !headers.is_empty() {
        let mut spans = vec![Span::styled("│", border_style)];
        for ci in 0..cols {
            let h = headers.get(ci).map(|s| s.as_str()).unwrap_or("");
            spans.push(Span::styled(
                format!(" {} ", pad_cell(h, widths[ci])),
                Style::default()
                    .fg(Color::Blue)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled("│", border_style));
        }
        out.push(Line::from(spans));
        out.push(make_rule("├", "┼", "┤"));
    }
    for row in rows {
        let mut spans = vec![Span::styled("│", border_style)];
        for ci in 0..cols {
            let c = row.get(ci).map(|s| s.as_str()).unwrap_or("");
            spans.push(Span::styled(
                format!(" {} ", pad_cell(c, widths[ci])),
                Style::default().fg(Color::Reset),
            ));
            spans.push(Span::styled("│", border_style));
        }
        out.push(Line::from(spans));
    }
    out.push(make_rule("└", "┴", "┘"));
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

    #[test]
    fn quick_open_matches_note_titles_and_chinese_queries() {
        assert!(quick_open_score("adb", "Android/adb environment.md").is_some());
        assert!(quick_open_score("dump", "Android/Android C 获取进程名与dump stack.md").is_some());
        assert!(quick_open_score("进程", "Android/Android C 获取进程名与dump stack.md").is_some());
        assert!(quick_open_score("android 进程", "Android/Android C 获取进程名与dump stack.md").is_some());
        assert!(quick_open_score("日记", "日记/2026-12-23 工作总结.md").is_some());
        assert_eq!(ContentViewMode::Preview.cycle(), ContentViewMode::Dual);
        assert_eq!(ContentViewMode::Dual.cycle(), ContentViewMode::Edit);
        assert_eq!(ContentViewMode::Edit.cycle(), ContentViewMode::Preview);
    }

    #[test]
    fn renders_markdown_with_tables_and_frontmatter_for_tui() {
        let md = "---\ntitle: 测试\ntags: [rust]\n---\n# 标题\n\n**加粗** 与 `code`\n\n| 名称 | 状态 |\n| --- | --- |\n| 同步 | 完成 |\n";
        let lines = render_markdown_to_tui_lines(md, 60);
        let joined: String = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("Properties"));
        assert!(joined.contains("标题"));
        assert!(joined.contains("┌"));
        assert!(joined.contains("同步"));
    }

    #[test]
    fn copy_on_select_extracts_cjk_wrapped_and_gutter_free_text() {
        // 1. Preview / CJK single-line & soft-wrapped extraction
        let preview_lines = vec![
            Line::from("Hello 世界 World"),
            Line::from("Second line"),
        ];
        let (mut wrapped, rows) = wrap_styled_lines(preview_lines, 10, 0);
        assert!(rows.len() >= 3);
        let sel_cjk = TextSelection {
            pane: SelectionPane::Preview,
            anchor_row: 0,
            anchor_col: 6, // '世' starts at display col 6
            focus_row: 0,
            focus_col: 9, // '界' occupies cols 8..10
            dragging: false,
        };
        assert_eq!(extract_selected_text(&rows, sel_cjk), "世界");
        apply_selection_highlight(&mut wrapped, sel_cjk, SelectionPane::Preview, 0);
        assert!(wrapped[0]
            .spans
            .iter()
            .any(|s| s.content.as_ref() == "世界" && s.style.bg == Some(Color::Blue)));

        // Soft-wrapped line joins without fake newline, real newline preserved
        let sel_all = TextSelection {
            pane: SelectionPane::Preview,
            anchor_row: 0,
            anchor_col: 0,
            focus_row: rows.len() - 1,
            focus_col: 40,
            dragging: false,
        };
        assert_eq!(
            extract_selected_text(&rows, sel_all),
            "Hello 世界 World\nSecond line"
        );

        // 2. Editor gutter ("   1 ") is excluded from copied text
        let ed_lines = vec![
            Line::from(vec![Span::raw("   1 "), Span::raw("fn main() {}")]),
            Line::from(vec![Span::raw("   2 "), Span::raw("println!(\"hi\");")]),
        ];
        let (_, ed_rows) = wrap_styled_lines(ed_lines, 40, 5);
        let sel_ed = TextSelection {
            pane: SelectionPane::Editor,
            anchor_row: 0,
            anchor_col: 0,
            focus_row: 1,
            focus_col: 30,
            dragging: false,
        };
        assert_eq!(
            extract_selected_text(&ed_rows, sel_ed),
            "fn main() {}\nprintln!(\"hi\");"
        );
    }
}
