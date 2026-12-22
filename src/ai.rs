use crate::config::AiConfig;
use crate::parser::{extract_all_tags, split_frontmatter};
use crate::search::find_ascii_case_insensitive;
use crate::todo::{TodoColor, TodoItem, TodoStore};
use crate::vault::{NoteKind, matches_wildcard, normalize_rel_path};
use chrono::Local;
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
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

/// Execute a single native tool call directly against the vault on disk.
pub fn execute_native_tool(
    vault_root: &Path,
    todo_file: &Path,
    active_note: Option<&ActiveNoteSnapshot>,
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
        "list_tags" => tool_list_tags(vault_root),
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
        .clamp(1, 300) as usize;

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

fn tool_list_tags(vault_root: &Path) -> String {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for (_, abs) in walk_vault_note_files(vault_root) {
        if let Ok(content) = fs::read_to_string(&abs) {
            for tag in extract_all_tags(&content) {
                *counts.entry(tag).or_insert(0) += 1;
            }
        }
    }
    let mut list: Vec<(String, usize)> = counts.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    list.truncate(80);
    json!({
        "tags": list.into_iter().map(|(tag, count)| json!({ "tag": tag, "count": count })).collect::<Vec<_>>()
    })
    .to_string()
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
    let mut store = TodoStore::load_from_file(todo_file.to_path_buf());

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
                        "category": t.category,
                        "tags": t.tags,
                    })
                })
                .collect();
            json!({ "count": items.len(), "items": items }).to_string()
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
            let item = TodoItem::new(
                title.to_string(),
                TodoColor::Blue,
                "General".to_string(),
                vec!["Important".to_string()],
                Local::now(),
            );
            let id = item.id.clone();
            store.add(item);
            *todo_modified = true;
            if let Ok(rel) = todo_file.strip_prefix(vault_root) {
                let rel_str = normalize_rel_path(rel);
                if !modified_files.contains(&rel_str) {
                    modified_files.push(rel_str);
                }
            }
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
                *todo_modified = true;
                if let Ok(rel) = todo_file.strip_prefix(vault_root) {
                    let rel_str = normalize_rel_path(rel);
                    if !modified_files.contains(&rel_str) {
                        modified_files.push(rel_str);
                    }
                }
                json!({ "ok": true, "toggled_id": tid }).to_string()
            } else {
                json!({ "error": "Matching todo not found" }).to_string()
            }
        }
        other => json!({ "error": format!("Unsupported todo action: {}", other) }).to_string(),
    }
}

/// Run a multi-step OpenAI-compatible chat turn with native vault tool calling (up to 8 tool hops).
pub fn run_agent_turn(
    cfg: &AiConfig,
    vault_root: &Path,
    todo_file: &Path,
    active_note: Option<&ActiveNoteSnapshot>,
    history: &[AiChatMessage],
    user_prompt: &str,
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
        .map(|a| format!(" Currently open note: `{}`.", a.rel_path))
        .unwrap_or_default();
    messages.push(json!({
        "role": "system",
        "content": format!(
            "You are MiD's fast, concise native AI assistant inside a local Markdown & Todo vault.{} Use the provided native tools (`list_files`, `search_vault`, `read_note`, `edit_note`, `write_note`, `get_active_note`, `list_tags`, `manage_todos`) whenever you need to find, read, create, or modify notes. Reply in the user's language.",
            active_hint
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
            result.tool_trace.push(trace_label);

            let tool_out = execute_native_tool(
                vault_root,
                todo_file,
                active_note,
                fn_name,
                &parsed_args,
                &mut result.modified_files,
                &mut result.todo_modified,
            );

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
    let tmp = std::env::temp_dir().join(format!("mid_ai_req_{}.json", uuid::Uuid::new_v4()));
    let body = serde_json::to_string(payload).map_err(|e| e.to_string())?;
    fs::write(&tmp, body).map_err(|e| e.to_string())?;

    let mut cmd = Command::new("curl");
    cmd.args([
        "-sS",
        "--connect-timeout",
        "15",
        "--max-time",
        "90",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
    ]);
    if !api_key.trim().is_empty() {
        cmd.arg("-H")
            .arg(format!("Authorization: Bearer {}", api_key.trim()));
    }
    cmd.args(["--data-binary", &format!("@{}", tmp.display()), endpoint]);

    let output = cmd.output();
    let _ = fs::remove_file(&tmp);

    let output = output.map_err(|e| format!("Failed to invoke curl: {}", e))?;
    if !output.status.success() {
        return Err(format!(
            "AI request failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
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

        // list_files
        let list_out = execute_native_tool(
            &tmp,
            &todo_path,
            None,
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
            "read_note",
            &json!({ "rel_path": "../secret.md" }),
            &mut modified,
            &mut todo_mod,
        );
        assert!(bad.contains("error"));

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
