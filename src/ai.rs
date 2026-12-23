use crate::config::AiConfig;
use crate::http_client::{http_agent, read_response_string};
use crate::parser::{extract_all_tags, split_frontmatter};
use crate::search::find_ascii_case_insensitive;
use crate::todo::{TodoColor, TodoItem, TodoStore, is_todo_md_path};
use crate::vault::{NoteKind, matches_wildcard, normalize_rel_path};
use chrono::{Duration, Local};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use walkdir::WalkDir;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiRole {
    User,
    Assistant,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AiChatMessage {
    #[serde(default)]
    pub ts: i64,
    pub role: AiRole,
    pub content: String,
    #[serde(default)]
    pub tool_trace: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiSessionSummary {
    pub id: String,
    pub title: String,
    pub message_count: usize,
    pub updated_ts: i64,
}

pub fn chats_dir(vault_root: &Path) -> PathBuf {
    crate::config::ensure_mid_dir(vault_root).join("chats")
}

pub fn new_session_id() -> String {
    let stamp = Local::now().format("%Y%m%d-%H%M%S");
    let suffix = &uuid::Uuid::new_v4().to_string()[..4];
    format!("{}-{}", stamp, suffix)
}

fn chat_session_path(vault_root: &Path, session_id: &str) -> PathBuf {
    let clean: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    let name = if clean.is_empty() {
        "default".to_string()
    } else {
        clean
    };
    chats_dir(vault_root).join(format!("{}.jsonl", name))
}

/// Append a single message as one JSON line into `<vault>/.mid/chats/<session_id>.jsonl`.
pub fn append_chat_message(vault_root: &Path, session_id: &str, msg: &AiChatMessage) {
    let dir = chats_dir(vault_root);
    let _ = fs::create_dir_all(&dir);
    let path = chat_session_path(vault_root, session_id);
    if let Ok(line) = serde_json::to_string(msg) {
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{}", line);
        }
    }
}

/// Load all messages from `<vault>/.mid/chats/<session_id>.jsonl`.
pub fn load_chat_session(vault_root: &Path, session_id: &str) -> Vec<AiChatMessage> {
    let path = chat_session_path(vault_root, session_id);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<AiChatMessage>(l).ok())
        .collect()
}

/// List all saved `.mid/chats/*.jsonl` sessions ordered newest-first.
pub fn list_chat_sessions(vault_root: &Path) -> Vec<AiSessionSummary> {
    let dir = vault_root.join(".mid").join("chats");
    let Ok(read_dir) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()).map(|s| s.to_string()) else {
            continue;
        };
        let msgs = load_chat_session(vault_root, &id);
        if msgs.is_empty() {
            continue;
        }
        let title = msgs
            .iter()
            .find(|m| m.role == AiRole::User && !m.content.trim().is_empty())
            .map(|m| {
                let first_line = m.content.lines().next().unwrap_or("").trim();
                let mut t: String = first_line.chars().take(38).collect();
                if first_line.chars().count() > 38 {
                    t.push('…');
                }
                t
            })
            .unwrap_or_else(|| id.clone());
        let updated_ts = msgs.iter().map(|m| m.ts).max().unwrap_or(0);
        sessions.push(AiSessionSummary {
            id,
            title,
            message_count: msgs.len(),
            updated_ts,
        });
    }
    sessions.sort_by(|a, b| b.updated_ts.cmp(&a.updated_ts).then_with(|| b.id.cmp(&a.id)));
    sessions
}

pub fn delete_chat_session(vault_root: &Path, session_id: &str) {
    let path = chat_session_path(vault_root, session_id);
    let _ = fs::remove_file(path);
}

#[derive(Clone, Debug)]
pub struct ActiveNoteSnapshot {
    pub rel_path: String,
    pub content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenTabSnapshot {
    pub rel_path: String,
    pub kind: String,
    pub is_active: bool,
    pub dirty: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorkspaceStateSnapshot {
    #[serde(default)]
    pub active_tab: Option<String>,
    #[serde(default)]
    pub active_todo_rel: Option<String>,
    #[serde(default)]
    pub open_tabs: Vec<OpenTabSnapshot>,
}

/// Live tool-call progress row shown while the AI is actively calling tools.
#[derive(Clone, Debug)]
pub struct AiToolProgress {
    pub label: String,
    pub done: bool,
    pub summary: String,
}

/// Persist live open tabs to `<vault>/.mid/workspace-state.local.json` (excluded from Git/WebDAV sync)
/// so external MCP clients can also inspect currently open tabs and the active note.
pub fn save_workspace_state(vault_root: &Path, state: &WorkspaceStateSnapshot) {
    let dir = crate::config::ensure_mid_dir(vault_root);
    let path = dir.join("workspace-state.local.json");
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = fs::write(path, json);
    }
}

pub fn load_workspace_state(vault_root: &Path) -> WorkspaceStateSnapshot {
    let path = vault_root.join(".mid").join("workspace-state.local.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

#[derive(Clone, Debug, Default)]
pub struct AiRunResult {
    pub assistant_reply: String,
    pub tool_trace: Vec<String>,
    pub modified_files: Vec<String>,
    pub todo_modified: bool,
}

#[derive(Debug, Deserialize)]
struct OpenAiResponse {
    choices: Option<Vec<OpenAiChoice>>,
    error: Option<OpenAiError>,
}

#[derive(Debug, Deserialize)]
struct OpenAiError {
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    message: OpenAiAssistantMessage,
}

#[derive(Debug, Deserialize, Serialize)]
struct OpenAiAssistantMessage {
    #[serde(default)]
    role: String,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<OpenAiToolCall>>,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
struct OpenAiToolCall {
    id: String,
    #[serde(rename = "type", default)]
    kind: String,
    function: OpenAiToolFunction,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
struct OpenAiToolFunction {
    name: String,
    arguments: String,
}

/// Safe path join strictly confined inside `vault_root` (blocks `..` and absolute escapes).
fn safe_vault_join(vault_root: &Path, rel_path: &str) -> Result<(String, PathBuf), String> {
    let clean = rel_path.trim().replace('\\', "/").trim_start_matches('/').to_string();
    if clean.is_empty() {
        return Err("Empty path".to_string());
    }
    let p = Path::new(&clean);
    for comp in p.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return Err(format!("Invalid relative vault path: {}", rel_path)),
        }
    }
    Ok((clean.clone(), vault_root.join(clean)))
}

/// Native high-performance tool definitions exposed to any OpenAI-compatible model (no vectorization).
fn tool_definitions() -> Value {
    json!([
        {
            "type": "function",
            "function": {
                "name": "list_files",
                "description": "List notes (.md, .todo.md, .txt) in the vault, optionally filtered by subfolder or wildcard pattern (e.g. '*.todo.md', '*meeting*').",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "folder": { "type": "string", "description": "Optional subfolder relative path" },
                        "pattern": { "type": "string", "description": "Optional wildcard pattern like '*design*'" },
                        "limit": { "type": "integer", "description": "Max files to return (default 80)" }
                    }
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "search_vault",
                "description": "Fast native full-text / regex / YAML search across all notes in the vault without vectorization. Returns matching file paths, line numbers, and snippets.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Search keyword or regex pattern" },
                        "regex": { "type": "boolean", "description": "Interpret query as regular expression" },
                        "yaml_only": { "type": "boolean", "description": "Search only YAML frontmatter" },
                        "limit": { "type": "integer", "description": "Max files to return (default 25)" }
                    },
                    "required": ["query"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "read_note",
                "description": "Read the content of a note by relative path, optionally specifying 1-based start_line and end_line.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "rel_path": { "type": "string", "description": "Relative path in vault, e.g. 'Notes/plan.md'" },
                        "start_line": { "type": "integer", "description": "Optional 1-based start line" },
                        "end_line": { "type": "integer", "description": "Optional 1-based inclusive end line" }
                    },
                    "required": ["rel_path"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "edit_note",
                "description": "Make a targeted edit to an existing note by replacing the first exact occurrence of old_text with new_text.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "rel_path": { "type": "string", "description": "Relative path of the note" },
                        "old_text": { "type": "string", "description": "Exact existing text to replace" },
                        "new_text": { "type": "string", "description": "Replacement text" }
                    },
                    "required": ["rel_path", "old_text", "new_text"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "write_note",
                "description": "Create a new note or overwrite an existing note with full content.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "rel_path": { "type": "string", "description": "Relative path (e.g. 'Daily/summary.md')" },
                        "content": { "type": "string", "description": "Full text content to write" }
                    },
                    "required": ["rel_path", "content"]
                }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_active_note",
                "description": "Get the currently open active note's path and content.",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "get_open_tabs",
                "description": "Get the list of all tabs currently open in MiD (relative path, note type, whether active, and dirty status).",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "list_tags",
                "description": "List all tags used across the vault along with note counts.",
                "parameters": { "type": "object", "properties": {} }
            }
        },
        {
            "type": "function",
            "function": {
                "name": "manage_todos",
                "description": "List, add, or toggle tasks in the active MiD todo list (.todo.md).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "add", "toggle"] },
                        "title": { "type": "string", "description": "Task title (for add, or fuzzy match for toggle)" },
                        "id": { "type": "string", "description": "Task ID (for toggle)" }
                    },
                    "required": ["action"]
                }
            }
        }
    ])
}

/// Convert MiD's OpenAI tool definitions into standard MCP `tools/list` descriptors (`inputSchema`).
pub fn mcp_tool_definitions() -> Vec<Value> {
    let defs = tool_definitions();
    defs.as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| {
            let f = item.get("function")?;
            Some(json!({
                "name": f.get("name")?.clone(),
                "description": f.get("description")?.clone(),
                "inputSchema": f.get("parameters")?.clone(),
            }))
        })
        .collect()
}

/// Execute a single native tool call directly against the vault on disk.
#[allow(clippy::too_many_arguments)]
pub fn execute_native_tool(
    vault_root: &Path,
    todo_file: &Path,
    active_note: Option<&ActiveNoteSnapshot>,
    open_tabs: &[OpenTabSnapshot],
    name: &str,
    args: &Value,
    modified_files: &mut Vec<String>,
    todo_modified: &mut bool,
) -> String {
    match name {
        "list_files" => tool_list_files(vault_root, args),
        "search_vault" => tool_search_vault(vault_root, args),
        "read_note" => tool_read_note(vault_root, args),
        "edit_note" => tool_edit_note(vault_root, args, modified_files),
        "write_note" => tool_write_note(vault_root, args, modified_files),
        "get_active_note" => match active_note {
            Some(a) => {
                let preview: String = a.content.chars().take(12_000).collect();
                json!({ "rel_path": a.rel_path, "content": preview }).to_string()
            }
            None => json!({ "error": "No note is currently open" }).to_string(),
        },
        "get_open_tabs" => {
            let active_tab = open_tabs
                .iter()
                .find(|t| t.is_active)
                .map(|t| t.rel_path.clone());
            json!({
                "active_tab": active_tab,
                "count": open_tabs.len(),
                "tabs": open_tabs,
            })
            .to_string()
        }
        "list_tags" => tool_list_tags(vault_root, args),
        "manage_todos" => tool_manage_todos(todo_file, args, modified_files, vault_root, todo_modified),
        other => json!({ "error": format!("Unknown tool: {}", other) }).to_string(),
    }
}

fn walk_vault_note_files(vault_root: &Path) -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    for entry in WalkDir::new(vault_root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            if e.depth() > 0 && name.starts_with('.') {
                return false;
            }
            !matches!(
                name.as_ref(),
                "node_modules" | "target" | ".git" | ".trash" | ".venv" | "__pycache__"
            )
        })
        .flatten()
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if NoteKind::from_path(path).is_none() {
            continue;
        }
        if let Ok(rel) = path.strip_prefix(vault_root) {
            files.push((normalize_rel_path(rel), path.to_path_buf()));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn tool_list_files(vault_root: &Path, args: &Value) -> String {
    let folder = args
        .get("folder")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().trim_matches('/'))
        .filter(|s| !s.is_empty());
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(80)
        .clamp(1, 20_000) as usize;

    let mut matched = Vec::new();
    let all = walk_vault_note_files(vault_root);
    let total_all = all.len();
    for (rel, _) in all {
        if let Some(dir) = folder {
            let prefix = format!("{}/", dir);
            if !rel.starts_with(&prefix) && rel != dir {
                continue;
            }
        }
        if let Some(pat) = pattern {
            let fname = rel.rsplit('/').next().unwrap_or(&rel);
            let p_wrapped = if pat.contains('*') || pat.contains('?') {
                pat.to_string()
            } else {
                format!("*{}*", pat)
            };
            if !matches_wildcard(&p_wrapped, &rel) && !matches_wildcard(&p_wrapped, fname) {
                continue;
            }
        }
        matched.push(rel);
        if matched.len() >= limit {
            break;
        }
    }
    json!({
        "total_vault_notes": total_all,
        "returned": matched.len(),
        "files": matched,
    })
    .to_string()
}

fn tool_search_vault(vault_root: &Path, args: &Value) -> String {
    let query = args
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    if query.is_empty() {
        return json!({ "error": "Query cannot be empty" }).to_string();
    }
    let use_regex = args.get("regex").and_then(|v| v.as_bool()).unwrap_or(false);
    let yaml_only = args
        .get("yaml_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(25)
        .clamp(1, 100) as usize;

    let compiled_re = if use_regex {
        match RegexBuilder::new(query).case_insensitive(true).build() {
            Ok(re) => Some(re),
            Err(e) => return json!({ "error": format!("Invalid regex: {}", e) }).to_string(),
        }
    } else {
        None
    };
    let q_lower = query.to_lowercase();
    let is_ascii = q_lower.is_ascii();

    let mut hits = Vec::new();
    for (rel, abs) in walk_vault_note_files(vault_root) {
        let Ok(meta) = fs::metadata(&abs) else {
            continue;
        };
        if meta.len() > 2 * 1024 * 1024 {
            continue;
        }
        let Ok(content) = fs::read_to_string(&abs) else {
            continue;
        };

        // Fast whole-file prefilter before scanning individual lines!
        if compiled_re.is_none() && !yaml_only {
            let found = if is_ascii {
                find_ascii_case_insensitive(&content, &q_lower).is_some()
            } else {
                content.to_lowercase().contains(&q_lower)
            };
            if !found {
                continue;
            }
        }

        let scan_str: String = if yaml_only {
            match split_frontmatter(&content).0 {
                Some(fm) => fm.raw,
                None => continue,
            }
        } else {
            content
        };

        let mut line_hits = Vec::new();
        for (idx, line) in scan_str.lines().enumerate() {
            let matched = if let Some(re) = &compiled_re {
                re.is_match(line)
            } else if is_ascii {
                find_ascii_case_insensitive(line, &q_lower).is_some()
            } else {
                line.to_lowercase().contains(&q_lower)
            };
            if matched {
                let snippet: String = line.chars().take(180).collect();
                line_hits.push(json!({ "line": idx + 1, "text": snippet }));
                if line_hits.len() >= 5 {
                    break;
                }
            }
        }

        if !line_hits.is_empty() {
            hits.push(json!({
                "rel_path": rel,
                "matches": line_hits,
            }));
            if hits.len() >= limit {
                break;
            }
        }
    }

    json!({
        "query": query,
        "hits_count": hits.len(),
        "hits": hits,
    })
    .to_string()
}

fn tool_read_note(vault_root: &Path, args: &Value) -> String {
    let rel = args.get("rel_path").and_then(|v| v.as_str()).unwrap_or("");
    let (clean, abs) = match safe_vault_join(vault_root, rel) {
        Ok(pair) => pair,
        Err(e) => return json!({ "error": e }).to_string(),
    };
    let content = match fs::read_to_string(&abs) {
        Ok(c) => c,
        Err(e) => return json!({ "error": format!("Cannot read {}: {}", clean, e) }).to_string(),
    };
    let lines: Vec<&str> = content.lines().collect();
    let total_lines = lines.len();
    let start = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .map(|n| n.saturating_sub(1) as usize)
        .unwrap_or(0)
        .min(total_lines);
    let end = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|n| (n as usize).min(total_lines))
        .unwrap_or_else(|| (start + 250).min(total_lines));

    let slice = lines[start..end.max(start)].join("\n");
    let truncated: String = slice.chars().take(14_000).collect();
    json!({
        "rel_path": clean,
        "total_lines": total_lines,
        "start_line": start + 1,
        "end_line": end.max(start),
        "content": truncated,
    })
    .to_string()
}

fn tool_edit_note(vault_root: &Path, args: &Value, modified_files: &mut Vec<String>) -> String {
    let rel = args.get("rel_path").and_then(|v| v.as_str()).unwrap_or("");
    let old_text = args.get("old_text").and_then(|v| v.as_str()).unwrap_or("");
    let new_text = args.get("new_text").and_then(|v| v.as_str()).unwrap_or("");
    if old_text.is_empty() {
        return json!({ "error": "old_text cannot be empty (use write_note to create/replace whole file)" }).to_string();
    }
    let (clean, abs) = match safe_vault_join(vault_root, rel) {
        Ok(pair) => pair,
        Err(e) => return json!({ "error": e }).to_string(),
    };
    let content = match fs::read_to_string(&abs) {
        Ok(c) => c,
        Err(e) => return json!({ "error": format!("Cannot read {}: {}", clean, e) }).to_string(),
    };
    if !content.contains(old_text) {
        return json!({ "error": format!("old_text was not found in {}", clean) }).to_string();
    }
    let updated = content.replacen(old_text, new_text, 1);
    if let Err(e) = fs::write(&abs, &updated) {
        return json!({ "error": format!("Failed to save {}: {}", clean, e) }).to_string();
    }
    if !modified_files.contains(&clean) {
        modified_files.push(clean.clone());
    }
    json!({ "ok": true, "rel_path": clean }).to_string()
}

fn tool_write_note(vault_root: &Path, args: &Value, modified_files: &mut Vec<String>) -> String {
    let rel = args.get("rel_path").and_then(|v| v.as_str()).unwrap_or("");
    let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
    let (clean, abs) = match safe_vault_join(vault_root, rel) {
        Ok(pair) => pair,
        Err(e) => return json!({ "error": e }).to_string(),
    };
    if let Some(parent) = abs.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return json!({ "error": format!("Cannot create folder: {}", e) }).to_string();
        }
    }
    if let Err(e) = fs::write(&abs, content) {
        return json!({ "error": format!("Cannot write {}: {}", clean, e) }).to_string();
    }
    if !modified_files.contains(&clean) {
        modified_files.push(clean.clone());
    }
    json!({ "ok": true, "rel_path": clean, "bytes": content.len() }).to_string()
}

fn tool_list_tags(vault_root: &Path, args: &Value) -> String {
    let include_files = args
        .get("include_files")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let filter_tag = args
        .get("tag")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().trim_start_matches('#').to_lowercase())
        .filter(|s| !s.is_empty());

    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (rel, abs) in walk_vault_note_files(vault_root) {
        if let Ok(content) = fs::read_to_string(&abs) {
            for tag in extract_all_tags(&content) {
                let entry = map.entry(tag).or_default();
                if entry.last().map(|s| s.as_str()) != Some(rel.as_str()) {
                    entry.push(rel.clone());
                }
            }
        }
    }

    if let Some(target) = filter_tag {
        let mut matched_files: Vec<String> = Vec::new();
        for (tag, files) in &map {
            let tl = tag.to_lowercase();
            if tl == target || tl.starts_with(&format!("{}/", target)) {
                for f in files {
                    if !matched_files.contains(f) {
                        matched_files.push(f.clone());
                    }
                }
            }
        }
        matched_files.sort();
        return json!({
            "tag": target,
            "count": matched_files.len(),
            "files": matched_files,
        })
        .to_string();
    }

    let mut list: Vec<(String, Vec<String>)> = map.into_iter().collect();
    list.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(&b.0)));
    list.truncate(if include_files { 300 } else { 80 });
    json!({
        "tags": list
            .into_iter()
            .map(|(tag, files)| {
                if include_files {
                    json!({ "tag": tag, "count": files.len(), "files": files })
                } else {
                    json!({ "tag": tag, "count": files.len() })
                }
            })
            .collect::<Vec<_>>()
    })
    .to_string()
}

fn parse_todo_color(name: &str) -> TodoColor {
    match name.trim().to_ascii_lowercase().as_str() {
        "red" => TodoColor::Red,
        "amber" | "orange" | "yellow" => TodoColor::Amber,
        "blue" => TodoColor::Blue,
        "green" => TodoColor::Green,
        "purple" | "violet" => TodoColor::Purple,
        "pink" => TodoColor::Pink,
        "slate" | "gray" | "grey" => TodoColor::Slate,
        _ => TodoColor::Blue,
    }
}

fn tool_manage_todos(
    todo_file: &Path,
    args: &Value,
    modified_files: &mut Vec<String>,
    vault_root: &Path,
    todo_modified: &mut bool,
) -> String {
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("list");

    // Allow targeting a specific `xxx.todo.md` file inside `vault_root` (safe path check!)
    let target_file = if let Some(rel) = args
        .get("path")
        .or_else(|| args.get("file"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        match safe_vault_join(vault_root, rel) {
            Ok((_, abs)) => abs,
            Err(err) => return json!({ "error": err }).to_string(),
        }
    } else {
        todo_file.to_path_buf()
    };

    let mark_modified = |target: &Path,
                         vault_root: &Path,
                         modified_files: &mut Vec<String>,
                         todo_modified: &mut bool| {
        *todo_modified = true;
        if let Ok(rel) = target.strip_prefix(vault_root) {
            let rel_str = normalize_rel_path(rel);
            if !modified_files.contains(&rel_str) {
                modified_files.push(rel_str);
            }
        }
    };

    let mut store = TodoStore::load_from_file(target_file.clone());

    match action {
        "list" => {
            let items: Vec<Value> = store
                .items
                .iter()
                .map(|t| {
                    json!({
                        "id": t.id,
                        "title": t.title,
                        "done": t.done,
                        "color": t.color.name(),
                        "category": t.category,
                        "tags": t.tags,
                        "start_time": t.start_time.to_rfc3339(),
                        "start_ms": t.start_time.timestamp_millis(),
                        "notes": t.notes,
                    })
                })
                .collect();
            let todo_files: Vec<String> = walk_vault_note_files(vault_root)
                .into_iter()
                .filter_map(|(rel, _)| if is_todo_md_path(&rel) { Some(rel) } else { None })
                .collect();
            let rel_file = target_file
                .strip_prefix(vault_root)
                .map(normalize_rel_path)
                .unwrap_or_else(|_| crate::todo::DEFAULT_TODO_FILENAME.to_string());
            json!({
                "file": rel_file,
                "todo_files": todo_files,
                "count": items.len(),
                "items": items,
            })
            .to_string()
        }
        "add" => {
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if title.is_empty() {
                return json!({ "error": "title is required to add a todo" }).to_string();
            }
            let color = args
                .get("color")
                .and_then(|v| v.as_str())
                .map(parse_todo_color)
                .unwrap_or(TodoColor::Blue);
            let category = args
                .get("category")
                .and_then(|v| v.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("General")
                .to_string();
            let tags: Vec<String> = args
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_else(|| vec!["Important".to_string()]);
            let start_offset_days = args
                .get("start_offset_days")
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let start_time = Local::now() + Duration::days(start_offset_days);

            let item = TodoItem::new(title.to_string(), color, category, tags, start_time);
            let id = item.id.clone();
            store.add(item);
            mark_modified(&target_file, vault_root, modified_files, todo_modified);
            json!({ "ok": true, "id": id, "title": title }).to_string()
        }
        "toggle" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let target_id = if !id.is_empty() {
                Some(id.to_string())
            } else if !title.is_empty() {
                store
                    .items
                    .iter()
                    .find(|t| t.title.to_lowercase().contains(&title))
                    .map(|t| t.id.clone())
            } else {
                None
            };
            if let Some(tid) = target_id {
                store.toggle_done(&tid);
                mark_modified(&target_file, vault_root, modified_files, todo_modified);
                json!({ "ok": true, "toggled_id": tid }).to_string()
            } else {
                json!({ "error": "Matching todo not found" }).to_string()
            }
        }
        "update" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if id.is_empty() {
                return json!({ "error": "id is required to update a todo" }).to_string();
            }
            let existing = match store.get(id) {
                Some(it) => it.clone(),
                None => return json!({ "error": "Todo not found" }).to_string(),
            };
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(existing.title);
            let category = args
                .get("category")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(existing.category);
            let color = args
                .get("color")
                .and_then(|v| v.as_str())
                .map(parse_todo_color)
                .unwrap_or(existing.color);
            let tags = args
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or(existing.tags);
            if store.update_item(id, title, category, tags, color) {
                mark_modified(&target_file, vault_root, modified_files, todo_modified);
                json!({ "ok": true, "id": id }).to_string()
            } else {
                json!({ "error": "Todo not found" }).to_string()
            }
        }
        "cycle_color" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if store.get(id).is_some() {
                store.cycle_color(id);
                mark_modified(&target_file, vault_root, modified_files, todo_modified);
                json!({ "ok": true, "id": id }).to_string()
            } else {
                json!({ "error": "Todo not found" }).to_string()
            }
        }
        "shift_days" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let delta = args.get("delta").and_then(|v| v.as_i64()).unwrap_or(0);
            if store.get(id).is_some() {
                store.shift_start_days(id, delta);
                mark_modified(&target_file, vault_root, modified_files, todo_modified);
                json!({ "ok": true, "id": id, "delta": delta }).to_string()
            } else {
                json!({ "error": "Todo not found" }).to_string()
            }
        }
        "set_category" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let category = args
                .get("category")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if store.set_category(id, category) {
                mark_modified(&target_file, vault_root, modified_files, todo_modified);
                json!({ "ok": true, "id": id }).to_string()
            } else {
                json!({ "error": "Todo not found" }).to_string()
            }
        }
        "toggle_tag" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            let tag = args.get("tag").and_then(|v| v.as_str()).unwrap_or("").trim();
            if !tag.is_empty() && store.toggle_tag(id, tag) {
                mark_modified(&target_file, vault_root, modified_files, todo_modified);
                json!({ "ok": true, "id": id, "tag": tag }).to_string()
            } else {
                json!({ "error": "Todo or tag not found" }).to_string()
            }
        }
        "delete" => {
            let id = args.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
            if store.get(id).is_some() {
                store.delete(id);
                mark_modified(&target_file, vault_root, modified_files, todo_modified);
                json!({ "ok": true, "deleted_id": id }).to_string()
            } else {
                json!({ "error": "Todo not found" }).to_string()
            }
        }
        other => json!({ "error": format!("Unsupported todo action: {}", other) }).to_string(),
    }
}

/// Fetch available model IDs from an OpenAI-compatible `/models` endpoint.
pub fn fetch_available_models(cfg: &AiConfig) -> Result<Vec<String>, String> {
    let base_url = cfg.base_url.trim().trim_end_matches('/');
    if base_url.is_empty() {
        return Err("AI Base URL is empty".to_string());
    }
    let trimmed_base = base_url
        .strip_suffix("/chat/completions")
        .unwrap_or(base_url)
        .trim_end_matches('/');
    let endpoint = format!("{}/models", trimmed_base);

    let agent = http_agent(10, 20);
    let mut req = agent.get(&endpoint).set("Accept", "application/json");
    if !cfg.api_key.trim().is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", cfg.api_key.trim()));
    }
    let body = match req.call() {
        Ok(resp) => read_response_string(resp)?,
        Err(ureq::Error::Status(_code, resp)) => read_response_string(resp)?,
        Err(ureq::Error::Transport(t)) => return Err(format!("Failed to fetch models: {}", t)),
    };
    parse_models_json(&body)
}

pub fn parse_models_json(body: &str) -> Result<Vec<String>, String> {
    let val: Value = serde_json::from_str(body).map_err(|e| {
        let preview: String = body.chars().take(200).collect();
        format!("Invalid /models response ({}): {}", e, preview)
    })?;
    if let Some(msg) = val
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|m| m.as_str())
    {
        return Err(msg.to_string());
    }
    let mut models = Vec::new();
    if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|s| s.as_str()) {
                if !id.trim().is_empty() {
                    models.push(id.trim().to_string());
                }
            }
        }
    } else if let Some(arr) = val.as_array() {
        for item in arr {
            if let Some(id) = item
                .as_str()
                .or_else(|| item.get("id").and_then(|s| s.as_str()))
            {
                if !id.trim().is_empty() {
                    models.push(id.trim().to_string());
                }
            }
        }
    }
    models.sort();
    models.dedup();
    if models.is_empty() {
        return Err("No models returned by endpoint".to_string());
    }
    Ok(models)
}

fn summarize_tool_output(fn_name: &str, tool_out: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(tool_out) else {
        return "done".to_string();
    };
    if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
        let short: String = err.chars().take(48).collect();
        return format!("error: {}", short);
    }
    match fn_name {
        "search_vault" => format!("{} file(s)", v["hits_count"].as_u64().unwrap_or(0)),
        "list_files" => format!("{} file(s)", v["returned"].as_u64().unwrap_or(0)),
        "get_open_tabs" => format!("{} tab(s)", v["count"].as_u64().unwrap_or(0)),
        "read_note" => format!("{} lines", v["total_lines"].as_u64().unwrap_or(0)),
        "edit_note" | "write_note" => "saved".to_string(),
        "list_tags" => format!(
            "{} tag(s)",
            v["tags"].as_array().map(|a| a.len()).unwrap_or(0)
        ),
        _ => "ok".to_string(),
    }
}

/// Run a multi-step OpenAI-compatible chat turn with native vault tool calling (up to 8 tool hops)
/// and optional live tool-call progress reporting.
#[allow(clippy::too_many_arguments)]
pub fn run_agent_turn(
    cfg: &AiConfig,
    vault_root: &Path,
    todo_file: &Path,
    active_note: Option<&ActiveNoteSnapshot>,
    open_tabs: &[OpenTabSnapshot],
    history: &[AiChatMessage],
    user_prompt: &str,
    live_tools: Option<Arc<Mutex<Vec<AiToolProgress>>>>,
) -> Result<AiRunResult, String> {
    let base_url = cfg.base_url.trim().trim_end_matches('/');
    if base_url.is_empty() {
        return Err("AI Base URL is empty — configure it in Settings".to_string());
    }
    let model = if cfg.model.trim().is_empty() {
        "gpt-4o-mini"
    } else {
        cfg.model.trim()
    };

    let endpoint = if base_url.ends_with("/chat/completions") {
        base_url.to_string()
    } else {
        format!("{}/chat/completions", base_url)
    };

    let mut messages: Vec<Value> = Vec::new();
    let active_hint = active_note
        .map(|a| format!(" Currently open active note: `{}`.", a.rel_path))
        .unwrap_or_default();
    let tabs_hint = if !open_tabs.is_empty() {
        format!(" Total open tabs: {}.", open_tabs.len())
    } else {
        String::new()
    };
    messages.push(json!({
        "role": "system",
        "content": format!(
            "You are MiD's fast, concise native AI assistant inside a local Markdown & Todo vault.{}{} Use the provided native tools (`list_files`, `search_vault`, `read_note`, `edit_note`, `write_note`, `get_active_note`, `get_open_tabs`, `list_tags`, `manage_todos`) whenever you need to inspect open tabs, find, read, create, or modify notes. Reply in the user's language.",
            active_hint, tabs_hint
        )
    }));

    // Keep last 12 turns for context efficiency
    let start_idx = history.len().saturating_sub(12);
    for m in &history[start_idx..] {
        messages.push(json!({
            "role": match m.role {
                AiRole::User => "user",
                AiRole::Assistant => "assistant",
            },
            "content": m.content,
        }));
    }
    messages.push(json!({
        "role": "user",
        "content": user_prompt,
    }));

    let tools = tool_definitions();
    let mut result = AiRunResult::default();

    for _step in 0..8 {
        let payload = json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
            "temperature": 0.2,
        });

        let resp_body = post_openai_json(&endpoint, &cfg.api_key, &payload)?;
        let parsed: OpenAiResponse = serde_json::from_str(&resp_body).map_err(|e| {
            let preview: String = resp_body.chars().take(240).collect();
            format!("Invalid AI JSON response ({}): {}", e, preview)
        })?;

        if let Some(err) = parsed.error {
            return Err(err
                .message
                .unwrap_or_else(|| "Unknown API error".to_string()));
        }
        let Some(choice) = parsed.choices.and_then(|mut c| {
            if c.is_empty() {
                None
            } else {
                Some(c.remove(0))
            }
        }) else {
            return Err("AI returned no choices".to_string());
        };

        let msg = choice.message;
        let tool_calls = msg.tool_calls.clone().unwrap_or_default();
        if tool_calls.is_empty() {
            result.assistant_reply = msg.content.unwrap_or_default().trim().to_string();
            return Ok(result);
        }

        // Push assistant message with tool_calls
        messages.push(json!({
            "role": "assistant",
            "content": msg.content,
            "tool_calls": tool_calls,
        }));

        // Execute each requested native tool locally
        for call in tool_calls {
            let fn_name = call.function.name.as_str();
            let parsed_args: Value =
                serde_json::from_str(&call.function.arguments).unwrap_or_else(|_| json!({}));

            let trace_label = match fn_name {
                "search_vault" => format!(
                    "search_vault(\"{}\")",
                    parsed_args
                        .get("query")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                ),
                "read_note" | "edit_note" | "write_note" => format!(
                    "{}({})",
                    fn_name,
                    parsed_args
                        .get("rel_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                ),
                _ => format!("{}()", fn_name),
            };
            let progress_idx = if let Some(ref tracker) = live_tools {
                let mut guard = tracker.lock().unwrap();
                let idx = guard.len();
                guard.push(AiToolProgress {
                    label: trace_label.clone(),
                    done: false,
                    summary: String::new(),
                });
                Some(idx)
            } else {
                None
            };

            let tool_out = execute_native_tool(
                vault_root,
                todo_file,
                active_note,
                open_tabs,
                fn_name,
                &parsed_args,
                &mut result.modified_files,
                &mut result.todo_modified,
            );

            let summary = summarize_tool_output(fn_name, &tool_out);
            result.tool_trace.push(format!("{} → {}", trace_label, summary));
            if let (Some(tracker), Some(pidx)) = (&live_tools, progress_idx) {
                if let Ok(mut guard) = tracker.lock() {
                    if let Some(entry) = guard.get_mut(pidx) {
                        entry.done = true;
                        entry.summary = summary;
                    }
                }
            }

            messages.push(json!({
                "role": "tool",
                "tool_call_id": call.id,
                "content": tool_out,
            }));
        }
    }

    result.assistant_reply = "Completed tool steps (max tool iterations reached).".to_string();
    Ok(result)
}

fn post_openai_json(endpoint: &str, api_key: &str, payload: &Value) -> Result<String, String> {
    let body = serde_json::to_string(payload).map_err(|e| e.to_string())?;
    let agent = http_agent(15, 90);
    let mut req = agent
        .post(endpoint)
        .set("Content-Type", "application/json")
        .set("Accept", "application/json");
    if !api_key.trim().is_empty() {
        req = req.set("Authorization", &format!("Bearer {}", api_key.trim()));
    }
    match req.send_bytes(body.as_bytes()) {
        Ok(resp) => read_response_string(resp),
        Err(ureq::Error::Status(_code, resp)) => read_response_string(resp),
        Err(ureq::Error::Transport(t)) => Err(format!("AI request failed: {}", t)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_ai_tools_search_read_edit_and_write_notes() {
        let tmp = std::env::temp_dir().join(format!("mid_ai_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(tmp.join("Notes")).unwrap();
        fs::write(
            tmp.join("Notes/spec.md"),
            "---\ntitle: Spec\ntags: [rust]\n---\n# MiD Spec\nFast native search.\n",
        )
        .unwrap();
        let todo_path = tmp.join("MiD.todo.md");

        let mut modified = Vec::new();
        let mut todo_mod = false;

        let tabs = vec![OpenTabSnapshot {
            rel_path: "Notes/spec.md".to_string(),
            kind: "Markdown".to_string(),
            is_active: true,
            dirty: false,
        }];

        // get_open_tabs
        let tabs_out = execute_native_tool(
            &tmp,
            &todo_path,
            None,
            &tabs,
            "get_open_tabs",
            &json!({}),
            &mut modified,
            &mut todo_mod,
        );
        assert!(tabs_out.contains("Notes/spec.md"));
        assert!(tabs_out.contains("\"count\":1"));

        // list_files
        let list_out = execute_native_tool(
            &tmp,
            &todo_path,
            None,
            &tabs,
            "list_files",
            &json!({ "pattern": "*.md" }),
            &mut modified,
            &mut todo_mod,
        );
        assert!(list_out.contains("Notes/spec.md"));

        // search_vault
        let search_out = execute_native_tool(
            &tmp,
            &todo_path,
            None,
            &tabs,
            "search_vault",
            &json!({ "query": "native search" }),
            &mut modified,
            &mut todo_mod,
        );
        assert!(search_out.contains("Notes/spec.md"));

        // edit_note
        let edit_out = execute_native_tool(
            &tmp,
            &todo_path,
            None,
            &tabs,
            "edit_note",
            &json!({
                "rel_path": "Notes/spec.md",
                "old_text": "Fast native search.",
                "new_text": "Ultra-fast native search without embeddings."
            }),
            &mut modified,
            &mut todo_mod,
        );
        assert!(edit_out.contains("\"ok\":true"));
        assert_eq!(modified, vec!["Notes/spec.md"]);

        // read_note confirms edit
        let read_out = execute_native_tool(
            &tmp,
            &todo_path,
            None,
            &tabs,
            "read_note",
            &json!({ "rel_path": "Notes/spec.md" }),
            &mut modified,
            &mut todo_mod,
        );
        assert!(read_out.contains("Ultra-fast native search"));

        // path traversal rejected
        let bad = execute_native_tool(
            &tmp,
            &todo_path,
            None,
            &tabs,
            "read_note",
            &json!({ "rel_path": "../secret.md" }),
            &mut modified,
            &mut todo_mod,
        );
        assert!(bad.contains("error"));

        // parse_models_json
        let models = parse_models_json(
            r#"{"data":[{"id":"gpt-4o-mini"},{"id":"gpt-4o"},{"id":"gpt-4o"}]}"#,
        )
        .unwrap();
        assert_eq!(models, vec!["gpt-4o", "gpt-4o-mini"]);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn jsonl_chat_sessions_persist_list_and_delete() {
        let tmp = std::env::temp_dir().join(format!("mid_chat_jsonl_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let sid = "20261223-014500-test";
        append_chat_message(
            &tmp,
            sid,
            &AiChatMessage {
                ts: 1000,
                role: AiRole::User,
                content: "帮我总结今天的笔记".to_string(),
                tool_trace: Vec::new(),
                device: "mbp".to_string(),
            },
        );
        append_chat_message(
            &tmp,
            sid,
            &AiChatMessage {
                ts: 1005,
                role: AiRole::Assistant,
                content: "已完成总结。".to_string(),
                tool_trace: vec!["search_vault(\"今天\")".to_string()],
                device: "mbp".to_string(),
            },
        );

        let loaded = load_chat_session(&tmp, sid);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].role, AiRole::User);
        assert_eq!(loaded[1].tool_trace, vec!["search_vault(\"今天\")"]);

        let sessions = list_chat_sessions(&tmp);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].id, sid);
        assert_eq!(sessions[0].title, "帮我总结今天的笔记");
        assert_eq!(sessions[0].message_count, 2);

        delete_chat_session(&tmp, sid);
        assert!(list_chat_sessions(&tmp).is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
