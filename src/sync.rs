use crate::config::{SyncConfig, SyncMode, ensure_mid_dir, sanitize_device_slug};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictSource {
    WebDav,
    Git,
}

#[derive(Clone, Debug)]
pub struct SyncConflict {
    pub rel_path: String,
    pub local_text: String,
    pub remote_text: String,
    #[allow(dead_code)]
    pub base_text: String,
    pub source: ConflictSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    KeepLocal,
    UseRemote,
    KeepBoth,
}

#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub uploaded: usize,
    pub downloaded: usize,
    pub auto_merged: usize,
    pub conflicts: Vec<SyncConflict>,
    pub changed_files: Vec<String>,
    pub summary: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct WebDavSyncState {
    #[serde(default)]
    files: BTreeMap<String, WebDavFileState>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct WebDavFileState {
    pub etag: String,
    pub hash: String,
    pub base_text: String,
}

fn fnv1a_hex(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

/// Attempt an automatic 3-way line-level merge between `base`, `local`, and `remote`.
///
/// - Identical or single-sided edits resolve cleanly.
/// - Disjoint (non-overlapping) multi-line edits on both sides are auto-merged cleanly.
/// - Overlapping edits to the same region return `Err(())` so the user can resolve manually.
pub fn try_auto_merge_3way(base: &str, local: &str, remote: &str) -> Result<String, ()> {
    if local == remote {
        return Ok(local.to_string());
    }
    if local == base {
        return Ok(remote.to_string());
    }
    if remote == base {
        return Ok(local.to_string());
    }

    let trailing_nl = local.ends_with('\n') || remote.ends_with('\n');
    let b_lines: Vec<&str> = base.lines().collect();
    let l_lines: Vec<&str> = local.lines().collect();
    let r_lines: Vec<&str> = remote.lines().collect();

    let l_hunks = diff_hunks(&b_lines, &l_lines);
    let r_hunks = diff_hunks(&b_lines, &r_lines);

    // Check for any overlapping hunks in base coordinates
    for lh in &l_hunks {
        for rh in &r_hunks {
            let overlaps = if lh.base_start == lh.base_end && rh.base_start == rh.base_end {
                lh.base_start == rh.base_start
            } else if lh.base_start == lh.base_end {
                lh.base_start >= rh.base_start && lh.base_start <= rh.base_end
            } else if rh.base_start == rh.base_end {
                rh.base_start >= lh.base_start && rh.base_start <= lh.base_end
            } else {
                lh.base_start < rh.base_end && rh.base_start < lh.base_end
            };
            if overlaps && lh.replacement != rh.replacement {
                return Err(());
            }
        }
    }

    // Merge all non-overlapping hunks ordered by base_start
    let mut all_hunks: Vec<&DiffHunk<'_>> = l_hunks.iter().chain(r_hunks.iter()).collect();
    all_hunks.sort_by_key(|h| (h.base_start, h.base_end));
    // Deduplicate identical hunks from both sides
    all_hunks.dedup_by(|a, b| {
        a.base_start == b.base_start
            && a.base_end == b.base_end
            && a.replacement == b.replacement
    });

    let mut out: Vec<&str> = Vec::with_capacity(l_lines.len().max(r_lines.len()) + 8);
    let mut cursor = 0usize;
    for h in all_hunks {
        if h.base_start < cursor {
            return Err(());
        }
        out.extend_from_slice(&b_lines[cursor..h.base_start]);
        out.extend_from_slice(&h.replacement);
        cursor = h.base_end;
    }
    if cursor < b_lines.len() {
        out.extend_from_slice(&b_lines[cursor..]);
    }

    let mut merged = out.join("\n");
    if trailing_nl && !merged.is_empty() {
        merged.push('\n');
    }
    Ok(merged)
}

#[derive(Debug)]
struct DiffHunk<'a> {
    base_start: usize,
    base_end: usize,
    replacement: Vec<&'a str>,
}

/// Compute minimal line diff hunks from `base` to `target` using LCS DP (fast for Markdown files).
fn diff_hunks<'a>(base: &[&'a str], target: &[&'a str]) -> Vec<DiffHunk<'a>> {
    // Trim common prefix & suffix to keep DP tiny even on large documents
    let mut prefix = 0usize;
    while prefix < base.len() && prefix < target.len() && base[prefix] == target[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (base.len() - prefix)
        && suffix < (target.len() - prefix)
        && base[base.len() - 1 - suffix] == target[target.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let b_mid = &base[prefix..base.len() - suffix];
    let t_mid = &target[prefix..target.len() - suffix];

    if b_mid.is_empty() && t_mid.is_empty() {
        return Vec::new();
    }

    // Fallback to a single hunk if the changed middle region is huge (>1500 lines)
    if b_mid.len() * t_mid.len() > 1_500_000 {
        return vec![DiffHunk {
            base_start: prefix,
            base_end: base.len() - suffix,
            replacement: t_mid.to_vec(),
        }];
    }

    let m = b_mid.len();
    let n = t_mid.len();
    let mut dp = vec![vec![0u32; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            if b_mid[i] == t_mid[j] {
                dp[i][j] = dp[i + 1][j + 1] + 1;
            } else {
                dp[i][j] = dp[i + 1][j].max(dp[i][j + 1]);
            }
        }
    }

    // Walk LCS alignment to emit contiguous hunks
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m || j < n {
        if i < m && j < n && b_mid[i] == t_mid[j] {
            i += 1;
            j += 1;
            continue;
        }
        let bi_start = i;
        let tj_start = j;
        while (i < m || j < n) && !(i < m && j < n && b_mid[i] == t_mid[j]) {
            if i < m && (j == n || dp[i + 1][j] >= dp[i][j + 1]) {
                i += 1;
            } else {
                j += 1;
            }
        }
        hunks.push(DiffHunk {
            base_start: prefix + bi_start,
            base_end: prefix + i,
            replacement: t_mid[tj_start..j].to_vec(),
        });
    }
    hunks
}

/// Run synchronization according to `cfg.mode` (WebDAV or Git), tagging commits & heartbeats with `device_name`.
pub fn run_sync(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
) -> Result<SyncReport, String> {
    let dev = if device_name.trim().is_empty() {
        "MiD-Device"
    } else {
        device_name.trim()
    };
    match cfg.mode {
        SyncMode::Off => Err("Sync is disabled in Settings".to_string()),
        SyncMode::WebDav => run_webdav_sync(vault_root, cfg, dev),
        SyncMode::Git => run_git_sync(vault_root, cfg, dev),
    }
}

/// Resolve a single conflict chosen by the user in the Conflict Modal.
pub fn resolve_conflict(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    conflict: &SyncConflict,
    choice: ConflictChoice,
) -> Result<String, String> {
    let dev = if device_name.trim().is_empty() {
        "MiD-Device"
    } else {
        device_name.trim()
    };
    let resolved_text = match choice {
        ConflictChoice::KeepLocal => conflict.local_text.clone(),
        ConflictChoice::UseRemote => conflict.remote_text.clone(),
        ConflictChoice::KeepBoth => format!(
            "{}\n\n---\n\n{}",
            conflict.local_text.trim_end(),
            conflict.remote_text.trim_start()
        ),
    };

    let abs = vault_root.join(&conflict.rel_path);
    if let Some(parent) = abs.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&abs, &resolved_text).map_err(|e| format!("Failed writing resolved file: {}", e))?;

    match conflict.source {
        ConflictSource::WebDav => {
            if !cfg.webdav_url.trim().is_empty() {
                let etag = webdav_put(cfg, &conflict.rel_path, &resolved_text)?;
                let mut state = load_webdav_state(vault_root, dev);
                state.files.insert(
                    conflict.rel_path.clone(),
                    WebDavFileState {
                        etag,
                        hash: fnv1a_hex(resolved_text.as_bytes()),
                        base_text: resolved_text.clone(),
                    },
                );
                save_webdav_state(vault_root, dev, &state);
            }
        }
        ConflictSource::Git => {
            let _ = run_git(vault_root, &["add", &conflict.rel_path]);
            // If no unmerged files remain, finish the merge commit and push
            let remaining = run_git(vault_root, &["diff", "--name-only", "--diff-filter=U"])
                .unwrap_or_default();
            if remaining.trim().is_empty() {
                let msg = format!("MiD: resolve conflict ({})", dev);
                let _ = run_git(vault_root, &["commit", "-m", &msg]);
                let _ = git_push_if_remote(vault_root, cfg);
            }
        }
    }

    Ok(resolved_text)
}

// =============================================================================
// WebDAV Sync Implementation (zero extra deps, uses system `curl`)
// =============================================================================

fn webdav_state_path(vault_root: &Path, device_name: &str) -> PathBuf {
    let slug = sanitize_device_slug(device_name);
    ensure_mid_dir(vault_root).join(format!("sync-state.{}.json", slug))
}

fn load_webdav_state(vault_root: &Path, device_name: &str) -> WebDavSyncState {
    let per_device = webdav_state_path(vault_root, device_name);
    let legacy = vault_root.join(".mid-sync-state.json");
    let path = if per_device.exists() {
        per_device
    } else {
        legacy
    };
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_webdav_state(vault_root: &Path, device_name: &str, state: &WebDavSyncState) {
    let path = webdav_state_path(vault_root, device_name);
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = fs::write(path, json);
    }
}

/// Shareable files synchronized across devices:
/// - Notes: `.md`, `.markdown`, `.txt`
/// - Vault MiD metadata: `.mid/config.json`, `.mid/pins.json`, `.mid/bookmarks.json`, `.mid/chats/*.jsonl`
/// Strictly EXCLUDES local secrets (`*.local.json`) and per-device sync state (`.mid/sync-state*.json`)!
pub fn is_syncable_note(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if lower.starts_with(".mid/sync-state")
        || lower.ends_with(".local.json")
        || lower == ".mid/.gitignore"
        || lower.starts_with(".mid/devices/")
    {
        return false;
    }
    if lower == ".mid/config.json"
        || lower == ".mid/pins.json"
        || lower == ".mid/bookmarks.json"
        || (lower.starts_with(".mid/chats/") && lower.ends_with(".jsonl"))
    {
        return true;
    }
    lower.ends_with(".md")
        || lower.ends_with(".markdown")
        || lower.ends_with(".txt")
}

fn collect_local_sync_files(vault_root: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for entry in WalkDir::new(vault_root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            if e.depth() == 1 && name == ".mid" {
                return true;
            }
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
        let Ok(rel) = entry.path().strip_prefix(vault_root) else {
            continue;
        };
        let rel_str = crate::vault::normalize_rel_path(rel);
        if !is_syncable_note(&rel_str) {
            continue;
        }
        if let Ok(content) = fs::read_to_string(entry.path()) {
            map.insert(rel_str, content);
        }
    }
    map
}

fn encode_url_path(rel_path: &str) -> String {
    rel_path
        .split('/')
        .map(|seg| {
            let mut out = String::new();
            for b in seg.as_bytes() {
                let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
                if unreserved {
                    out.push(*b as char);
                } else {
                    out.push_str(&format!("%{:02X}", b));
                }
            }
            out
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn webdav_base_url(cfg: &SyncConfig) -> Result<String, String> {
    let url = cfg.webdav_url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Err("WebDAV URL is empty — configure it in Settings".to_string());
    }
    Ok(url.to_string())
}

fn curl_base_cmd(cfg: &SyncConfig) -> Command {
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--connect-timeout", "10", "--max-time", "30"]);
    if !cfg.webdav_user.trim().is_empty() || !cfg.webdav_password.is_empty() {
        cmd.arg("-u").arg(format!(
            "{}:{}",
            cfg.webdav_user.trim(),
            cfg.webdav_password
        ));
    }
    cmd
}

/// List remote files & ETags using WebDAV `PROPFIND Depth: infinity` (falling back to Depth: 1).
fn webdav_propfind(cfg: &SyncConfig) -> Result<BTreeMap<String, String>, String> {
    let base = webdav_base_url(cfg)?;
    let body = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:getetag/><d:resourcetype/></d:prop></d:propfind>"#;

    let output = curl_base_cmd(cfg)
        .args([
            "-X",
            "PROPFIND",
            "-H",
            "Depth: infinity",
            "-H",
            "Content-Type: application/xml; charset=utf-8",
            "--data-binary",
            body,
            &format!("{}/", base),
        ])
        .output()
        .map_err(|e| format!("Failed to invoke curl for WebDAV: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("WebDAV PROPFIND failed: {}", stderr.trim()));
    }

    let xml = String::from_utf8_lossy(&output.stdout);
    Ok(parse_propfind_xml(&base, &xml))
}

fn extract_xml_tag<'a>(chunk: &'a str, tag_local: &str) -> Option<&'a str> {
    let lower = chunk.to_ascii_lowercase();
    // Match `<tag`, `<d:tag`, `<lp1:tag`, etc.
    let needle = format!("{}>", tag_local);
    let open_end = lower
        .match_indices(&needle)
        .find(|(idx, _)| {
            if *idx == 0 {
                return false;
            }
            let prev = lower.as_bytes()[*idx - 1];
            prev == b'<' || prev == b':'
        })
        .map(|(idx, _)| idx + needle.len())?;

    let rest_lower = &lower[open_end..];
    let close_needle = format!("{}>", tag_local);
    let rel_close = rest_lower
        .match_indices(&close_needle)
        .find(|(idx, _)| {
            if *idx == 0 {
                return false;
            }
            let before = &rest_lower[..*idx];
            before.ends_with("</") || before.contains("</") && before.ends_with(':')
        })
        .map(|(idx, _)| {
            // Walk back to '<'
            rest_lower[..idx].rfind('<').unwrap_or(idx)
        })?;

    Some(&chunk[open_end..open_end + rel_close])
}

fn parse_propfind_xml(base_url: &str, xml: &str) -> BTreeMap<String, String> {
    let mut files = BTreeMap::new();
    let base_path = base_url
        .split("://")
        .nth(1)
        .and_then(|rest| rest.find('/').map(|idx| &rest[idx..]))
        .unwrap_or("")
        .trim_end_matches('/');

    // Split responses cleanly (case-insensitive `<d:response` or `<response`)
    let lower = xml.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("response>") {
        let start = pos + rel;
        let end = lower[start + 9..]
            .find("response>")
            .map(|r| start + 9 + r)
            .unwrap_or(xml.len());
        let chunk = &xml[start..end];
        pos = end.min(xml.len());

        let is_collection = chunk.to_ascii_lowercase().contains("collection");
        if is_collection {
            continue;
        }
        let Some(href_raw) = extract_xml_tag(chunk, "href") else {
            continue;
        };
        let href = percent_decode(href_raw.trim());
        // Strip scheme/host if absolute
        let path_part = if let Some(after_scheme) = href.split("://").nth(1) {
            after_scheme
                .find('/')
                .map(|i| &after_scheme[i..])
                .unwrap_or("")
        } else {
            href.as_str()
        };

        let rel_path = path_part
            .strip_prefix(base_path)
            .unwrap_or(path_part)
            .trim_start_matches('/')
            .to_string();

        if rel_path.is_empty() || !is_syncable_note(&rel_path) {
            continue;
        }
        let etag = extract_xml_tag(chunk, "getetag")
            .unwrap_or("")
            .trim()
            .trim_matches('"')
            .to_string();
        files.insert(rel_path, etag);
    }

    files
}

fn webdav_get(cfg: &SyncConfig, rel_path: &str) -> Result<String, String> {
    let base = webdav_base_url(cfg)?;
    let url = format!("{}/{}", base, encode_url_path(rel_path));
    let output = curl_base_cmd(cfg)
        .args(["-f", &url])
        .output()
        .map_err(|e| format!("WebDAV GET error: {}", e))?;
    if !output.status.success() {
        return Err(format!(
            "WebDAV GET {} failed: {}",
            rel_path,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn webdav_ensure_parents(cfg: &SyncConfig, rel_path: &str, created: &mut BTreeSet<String>) {
    let base = match webdav_base_url(cfg) {
        Ok(b) => b,
        Err(_) => return,
    };
    let parts: Vec<&str> = rel_path.split('/').collect();
    if parts.len() <= 1 {
        return;
    }
    let mut accum = String::new();
    for dir in &parts[..parts.len() - 1] {
        if !accum.is_empty() {
            accum.push('/');
        }
        accum.push_str(dir);
        if created.insert(accum.clone()) {
            let url = format!("{}/{}", base, encode_url_path(&accum));
            let _ = curl_base_cmd(cfg).args(["-X", "MKCOL", &url]).output();
        }
    }
}

fn webdav_put(cfg: &SyncConfig, rel_path: &str, content: &str) -> Result<String, String> {
    let base = webdav_base_url(cfg)?;
    let url = format!("{}/{}", base, encode_url_path(rel_path));
    let tmp = std::env::temp_dir().join(format!("mid_dav_{}.tmp", uuid::Uuid::new_v4()));
    fs::write(&tmp, content).map_err(|e| e.to_string())?;

    let output = curl_base_cmd(cfg)
        .args([
            "-f",
            "-i",
            "-X",
            "PUT",
            "-H",
            "Content-Type: text/plain; charset=utf-8",
            "--data-binary",
            &format!("@{}", tmp.display()),
            &url,
        ])
        .output();
    let _ = fs::remove_file(&tmp);

    let output = output.map_err(|e| format!("WebDAV PUT error: {}", e))?;
    if !output.status.success() {
        return Err(format!(
            "WebDAV PUT {} failed: {}",
            rel_path,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }

    let resp = String::from_utf8_lossy(&output.stdout);
    let etag = resp
        .lines()
        .find_map(|l| {
            let lower = l.to_ascii_lowercase();
            if lower.starts_with("etag:") {
                Some(l[5..].trim().trim_matches('"').to_string())
            } else {
                None
            }
        })
        .unwrap_or_else(|| fnv1a_hex(content.as_bytes()));
    Ok(etag)
}

fn run_webdav_sync(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
) -> Result<SyncReport, String> {
    let remote_files = webdav_propfind(cfg)?;
    let local_files = collect_local_sync_files(vault_root);
    let mut state = load_webdav_state(vault_root, device_name);
    let mut created_dirs = BTreeSet::new();
    let mut report = SyncReport::default();

    let mut all_paths: BTreeSet<String> = BTreeSet::new();
    all_paths.extend(local_files.keys().cloned());
    all_paths.extend(remote_files.keys().cloned());

    for rel in all_paths {
        let local_opt = local_files.get(&rel);
        let remote_etag_opt = remote_files.get(&rel);
        let prev_opt = state.files.get(&rel).cloned();

        match (local_opt, remote_etag_opt) {
            // Only exists locally -> upload
            (Some(local_text), None) => {
                webdav_ensure_parents(cfg, &rel, &mut created_dirs);
                let etag = webdav_put(cfg, &rel, local_text)?;
                state.files.insert(
                    rel.clone(),
                    WebDavFileState {
                        etag,
                        hash: fnv1a_hex(local_text.as_bytes()),
                        base_text: local_text.clone(),
                    },
                );
                report.uploaded += 1;
            }
            // Only exists remotely -> download
            (None, Some(remote_etag)) => {
                let remote_text = webdav_get(cfg, &rel)?;
                let abs = vault_root.join(&rel);
                if let Some(parent) = abs.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                fs::write(&abs, &remote_text).map_err(|e| e.to_string())?;
                state.files.insert(
                    rel.clone(),
                    WebDavFileState {
                        etag: remote_etag.clone(),
                        hash: fnv1a_hex(remote_text.as_bytes()),
                        base_text: remote_text,
                    },
                );
                report.downloaded += 1;
                report.changed_files.push(rel);
            }
            // Exists on both sides
            (Some(local_text), Some(remote_etag)) => {
                let local_hash = fnv1a_hex(local_text.as_bytes());
                let local_changed = prev_opt
                    .as_ref()
                    .map(|p| p.hash != local_hash)
                    .unwrap_or(true);
                let remote_changed = prev_opt
                    .as_ref()
                    .map(|p| p.etag.is_empty() || remote_etag.is_empty() || p.etag != *remote_etag)
                    .unwrap_or(true);

                if !local_changed && !remote_changed {
                    continue;
                }
                if local_changed && !remote_changed {
                    webdav_ensure_parents(cfg, &rel, &mut created_dirs);
                    let etag = webdav_put(cfg, &rel, local_text)?;
                    state.files.insert(
                        rel.clone(),
                        WebDavFileState {
                            etag,
                            hash: local_hash,
                            base_text: local_text.clone(),
                        },
                    );
                    report.uploaded += 1;
                    continue;
                }

                // Remote changed (or first sync): fetch remote text
                let remote_text = webdav_get(cfg, &rel)?;
                if remote_text == *local_text {
                    state.files.insert(
                        rel.clone(),
                        WebDavFileState {
                            etag: remote_etag.clone(),
                            hash: local_hash,
                            base_text: local_text.clone(),
                        },
                    );
                    continue;
                }

                if !local_changed {
                    // Pure fast-forward download
                    let abs = vault_root.join(&rel);
                    fs::write(&abs, &remote_text).map_err(|e| e.to_string())?;
                    state.files.insert(
                        rel.clone(),
                        WebDavFileState {
                            etag: remote_etag.clone(),
                            hash: fnv1a_hex(remote_text.as_bytes()),
                            base_text: remote_text,
                        },
                    );
                    report.downloaded += 1;
                    report.changed_files.push(rel);
                    continue;
                }

                // Both modified! Attempt automatic 3-way merge first
                let base_text = prev_opt
                    .as_ref()
                    .map(|p| p.base_text.as_str())
                    .unwrap_or("");
                match try_auto_merge_3way(base_text, local_text, &remote_text) {
                    Ok(merged) => {
                        let abs = vault_root.join(&rel);
                        fs::write(&abs, &merged).map_err(|e| e.to_string())?;
                        webdav_ensure_parents(cfg, &rel, &mut created_dirs);
                        let etag = webdav_put(cfg, &rel, &merged)?;
                        state.files.insert(
                            rel.clone(),
                            WebDavFileState {
                                etag,
                                hash: fnv1a_hex(merged.as_bytes()),
                                base_text: merged,
                            },
                        );
                        report.auto_merged += 1;
                        report.changed_files.push(rel);
                    }
                    Err(()) => {
                        report.conflicts.push(SyncConflict {
                            rel_path: rel,
                            local_text: local_text.clone(),
                            remote_text,
                            base_text: base_text.to_string(),
                            source: ConflictSource::WebDav,
                        });
                    }
                }
            }
            (None, None) => {}
        }
    }

    save_webdav_state(vault_root, device_name, &state);
    // Upload lightweight device heartbeat `.mid/devices/<slug>.json` so other machines can see who last synced
    let slug = sanitize_device_slug(device_name);
    let device_rel = format!(".mid/devices/{}.json", slug);
    let heartbeat = serde_json::json!({
        "device_name": device_name,
        "last_sync": Local::now().to_rfc3339(),
    })
    .to_string();
    webdav_ensure_parents(cfg, &device_rel, &mut created_dirs);
    let _ = webdav_put(cfg, &device_rel, &heartbeat);

    report.summary = format!(
        "[{}] WebDAV: ↑{} ↓{} ⚡{} ⚠{}",
        device_name,
        report.uploaded,
        report.downloaded,
        report.auto_merged,
        report.conflicts.len()
    );
    Ok(report)
}

// =============================================================================
// Git Sync Implementation (uses system `git`)
// =============================================================================

fn run_git(vault_root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .current_dir(vault_root)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to run git: {}", e))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        Err(format!("{}{}", stderr.trim(), stdout.trim()))
    }
}

fn git_push_if_remote(vault_root: &Path, cfg: &SyncConfig) -> Result<(), String> {
    let remotes = run_git(vault_root, &["remote"]).unwrap_or_default();
    if remotes.trim().is_empty() {
        if !cfg.git_remote.trim().is_empty() {
            let _ = run_git(vault_root, &["remote", "add", "origin", cfg.git_remote.trim()]);
        } else {
            return Ok(());
        }
    }
    let _ = run_git(vault_root, &["push"]);
    Ok(())
}

fn run_git_sync(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
) -> Result<SyncReport, String> {
    let mut report = SyncReport::default();
    let _ = ensure_mid_dir(vault_root);

    // Ensure git repo exists
    if !vault_root.join(".git").exists() {
        run_git(vault_root, &["init"])?;
        if !cfg.git_remote.trim().is_empty() {
            let _ = run_git(
                vault_root,
                &["remote", "add", "origin", cfg.git_remote.trim()],
            );
        }
    } else if !cfg.git_remote.trim().is_empty() {
        let remotes = run_git(vault_root, &["remote"]).unwrap_or_default();
        if !remotes.lines().any(|l| l.trim() == "origin") {
            let _ = run_git(
                vault_root,
                &["remote", "add", "origin", cfg.git_remote.trim()],
            );
        }
    }

    // 1. Stage & commit local changes if any (tagged with this machine's device name!)
    let status = run_git(vault_root, &["status", "--porcelain"]).unwrap_or_default();
    if !status.trim().is_empty() {
        let _ = run_git(vault_root, &["add", "-A"]);
        let commit_msg = format!("MiD sync ({})", device_name);
        let _ = run_git(vault_root, &["commit", "-m", &commit_msg]);
        report.uploaded += status.lines().count();
    }

    // 2. Pull if a remote exists
    let remotes = run_git(vault_root, &["remote"]).unwrap_or_default();
    if !remotes.trim().is_empty() {
        let pull_res = run_git(vault_root, &["pull", "--no-rebase"]);
        if pull_res.is_err() {
            // Check for unmerged conflict files
            let unmerged = run_git(vault_root, &["diff", "--name-only", "--diff-filter=U"])
                .unwrap_or_default();
            for rel in unmerged.lines().map(|l| l.trim()).filter(|l| !l.is_empty()) {
                let base_text =
                    run_git(vault_root, &["show", &format!(":1:{}", rel)]).unwrap_or_default();
                let local_text =
                    run_git(vault_root, &["show", &format!(":2:{}", rel)]).unwrap_or_default();
                let remote_text =
                    run_git(vault_root, &["show", &format!(":3:{}", rel)]).unwrap_or_default();

                match try_auto_merge_3way(&base_text, &local_text, &remote_text) {
                    Ok(merged) => {
                        let abs = vault_root.join(rel);
                        let _ = fs::write(&abs, &merged);
                        let _ = run_git(vault_root, &["add", rel]);
                        report.auto_merged += 1;
                        report.changed_files.push(rel.to_string());
                    }
                    Err(()) => {
                        report.conflicts.push(SyncConflict {
                            rel_path: rel.to_string(),
                            local_text,
                            remote_text,
                            base_text,
                            source: ConflictSource::Git,
                        });
                    }
                }
            }
            if report.conflicts.is_empty() {
                let merge_msg = format!("MiD auto-merge ({})", device_name);
                let _ = run_git(vault_root, &["commit", "-m", &merge_msg]);
                let _ = git_push_if_remote(vault_root, cfg);
            }
        } else {
            // Clean pull -> push local commits
            let _ = git_push_if_remote(vault_root, cfg);
            if let Ok(changed) = run_git(vault_root, &["diff", "--name-only", "HEAD@{1}..HEAD"]) {
                for f in changed.lines().filter(|l| !l.trim().is_empty()) {
                    report.downloaded += 1;
                    report.changed_files.push(f.trim().to_string());
                }
            }
        }
    }

    report.summary = format!(
        "[{}] Git: ↑{} ↓{} ⚡{} ⚠{}",
        device_name,
        report.uploaded,
        report.downloaded,
        report.auto_merged,
        report.conflicts.len()
    );
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_merges_non_overlapping_3way_edits() {
        let base = "line 1\nline 2\nline 3\nline 4\n";
        let local = "line 1 LOCAL\nline 2\nline 3\nline 4\n";
        let remote = "line 1\nline 2\nline 3\nline 4 REMOTE\n";
        let merged = try_auto_merge_3way(base, local, remote).expect("should auto-merge");
        assert_eq!(merged, "line 1 LOCAL\nline 2\nline 3\nline 4 REMOTE\n");
    }

    #[test]
    fn detects_overlapping_3way_conflict() {
        let base = "title\nbody line\nend\n";
        let local = "title\nlocal edit\nend\n";
        let remote = "title\nremote edit\nend\n";
        assert!(try_auto_merge_3way(base, local, remote).is_err());
    }

    #[test]
    fn parses_webdav_propfind_xml_cleanly() {
        let xml = r#"<?xml version="1.0"?>
        <d:multistatus xmlns:d="DAV:">
          <d:response>
            <d:href>/dav/vault/</d:href>
            <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat>
          </d:response>
          <d:response>
            <d:href>/dav/vault/Notes/Hello%20World.md</d:href>
            <d:propstat><d:prop><d:getetag>"abc123"</d:getetag><d:resourcetype/></d:prop></d:propstat>
          </d:response>
        </d:multistatus>"#;
        let files = parse_propfind_xml("https://cloud.example.com/dav/vault", xml);
        assert_eq!(
            files.get("Notes/Hello World.md").map(|s| s.as_str()),
            Some("abc123")
        );
    }

    #[test]
    fn sync_includes_mid_config_and_jsonl_chats_but_excludes_local_state() {
        assert!(is_syncable_note(".mid/config.json"));
        assert!(is_syncable_note(".mid/pins.json"));
        assert!(is_syncable_note(".mid/chats/20261223-014500-ab12.jsonl"));
        assert!(is_syncable_note("Notes/plan.md"));
        assert!(!is_syncable_note(".mid/sync-state.mbp.json"));
        assert!(!is_syncable_note(".mid/secrets.local.json"));
        assert!(!is_syncable_note(".mid/.gitignore"));
    }
}
