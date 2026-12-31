use crate::config::{SyncConfig, SyncMode, ensure_mid_dir, sanitize_device_slug};
use crate::crypto::{E2EE_DIR, E2EE_FILES_DIR, E2EE_MANIFEST_PATH, E2eeKeys, E2eeManifest};
use crate::http_client::{
    basic_auth_header, http_agent, no_window_command, read_response_bytes, read_response_string,
};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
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
    pub local_modified: Option<String>,
    pub remote_modified: Option<String>,
    pub source: ConflictSource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffLineKind {
    Same,
    Added,
    Removed,
    Changed,
}

#[derive(Clone, Debug)]
pub struct ConflictDiffRow {
    pub local_line_no: Option<usize>,
    pub local_text: String,
    pub local_kind: DiffLineKind,
    pub remote_line_no: Option<usize>,
    pub remote_text: String,
    pub remote_kind: DiffLineKind,
}

/// Compute aligned side-by-side diff rows between `local` and `remote` for conflict inspection.
/// Uses exact LCS alignment (falling back to index-paired diff for very large files > 1200 lines)
/// and pairs adjacent deletions/insertions into `Changed` rows so edits align horizontally.
pub fn compute_side_by_side_diff(local: &str, remote: &str) -> Vec<ConflictDiffRow> {
    let a: Vec<&str> = local.lines().collect();
    let b: Vec<&str> = remote.lines().collect();
    let n = a.len();
    let m = b.len();

    if n == 0 && m == 0 {
        return Vec::new();
    }

    // Fast fallback for huge files so the UI modal opens instantaneously.
    if n.saturating_mul(m) > 1_200_000 {
        let max_len = n.max(m);
        let mut rows = Vec::with_capacity(max_len);
        for i in 0..max_len {
            match (a.get(i), b.get(i)) {
                (Some(&la), Some(&rb)) => {
                    let kind = if la == rb {
                        DiffLineKind::Same
                    } else {
                        DiffLineKind::Changed
                    };
                    rows.push(ConflictDiffRow {
                        local_line_no: Some(i + 1),
                        local_text: la.to_string(),
                        local_kind: kind,
                        remote_line_no: Some(i + 1),
                        remote_text: rb.to_string(),
                        remote_kind: kind,
                    });
                }
                (Some(&la), None) => rows.push(ConflictDiffRow {
                    local_line_no: Some(i + 1),
                    local_text: la.to_string(),
                    local_kind: DiffLineKind::Removed,
                    remote_line_no: None,
                    remote_text: String::new(),
                    remote_kind: DiffLineKind::Removed,
                }),
                (None, Some(&rb)) => rows.push(ConflictDiffRow {
                    local_line_no: None,
                    local_text: String::new(),
                    local_kind: DiffLineKind::Added,
                    remote_line_no: Some(i + 1),
                    remote_text: rb.to_string(),
                    remote_kind: DiffLineKind::Added,
                }),
                (None, None) => {}
            }
        }
        return rows;
    }

    // Trim common prefix & suffix before DP for O(diff^2) speed on typical edits
    let mut prefix = 0usize;
    while prefix < n && prefix < m && a[prefix] == b[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < (n - prefix)
        && suffix < (m - prefix)
        && a[n - 1 - suffix] == b[m - 1 - suffix]
    {
        suffix += 1;
    }

    let mut rows = Vec::with_capacity(n.max(m));
    for i in 0..prefix {
        rows.push(ConflictDiffRow {
            local_line_no: Some(i + 1),
            local_text: a[i].to_string(),
            local_kind: DiffLineKind::Same,
            remote_line_no: Some(i + 1),
            remote_text: b[i].to_string(),
            remote_kind: DiffLineKind::Same,
        });
    }

    let ma = &a[prefix..n - suffix];
    let mb = &b[prefix..m - suffix];
    let an = ma.len();
    let bm = mb.len();

    let mut dp = vec![vec![0u32; bm + 1]; an + 1];
    for i in (0..an).rev() {
        for j in (0..bm).rev() {
            dp[i][j] = if ma[i] == mb[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut i = 0usize;
    let mut j = 0usize;
    while i < an || j < bm {
        if i < an && j < bm && ma[i] == mb[j] {
            rows.push(ConflictDiffRow {
                local_line_no: Some(prefix + i + 1),
                local_text: ma[i].to_string(),
                local_kind: DiffLineKind::Same,
                remote_line_no: Some(prefix + j + 1),
                remote_text: mb[j].to_string(),
                remote_kind: DiffLineKind::Same,
            });
            i += 1;
            j += 1;
        } else {
            let mut del_chunk = Vec::new();
            let mut add_chunk = Vec::new();
            while (i < an || j < bm) && !(i < an && j < bm && ma[i] == mb[j]) {
                if i < an && (j == bm || dp[i + 1][j] >= dp[i][j + 1]) {
                    del_chunk.push((prefix + i + 1, ma[i]));
                    i += 1;
                } else if j < bm {
                    add_chunk.push((prefix + j + 1, mb[j]));
                    j += 1;
                }
            }
            let pair_len = del_chunk.len().max(add_chunk.len());
            for k in 0..pair_len {
                match (del_chunk.get(k), add_chunk.get(k)) {
                    (Some(&(ln, lt)), Some(&(rn, rt))) => rows.push(ConflictDiffRow {
                        local_line_no: Some(ln),
                        local_text: lt.to_string(),
                        local_kind: DiffLineKind::Changed,
                        remote_line_no: Some(rn),
                        remote_text: rt.to_string(),
                        remote_kind: DiffLineKind::Changed,
                    }),
                    (Some(&(ln, lt)), None) => rows.push(ConflictDiffRow {
                        local_line_no: Some(ln),
                        local_text: lt.to_string(),
                        local_kind: DiffLineKind::Removed,
                        remote_line_no: None,
                        remote_text: String::new(),
                        remote_kind: DiffLineKind::Removed,
                    }),
                    (None, Some(&(rn, rt))) => rows.push(ConflictDiffRow {
                        local_line_no: None,
                        local_text: String::new(),
                        local_kind: DiffLineKind::Added,
                        remote_line_no: Some(rn),
                        remote_text: rt.to_string(),
                        remote_kind: DiffLineKind::Added,
                    }),
                    (None, None) => {}
                }
            }
        }
    }

    for k in 0..suffix {
        let ai = n - suffix + k;
        let bi = m - suffix + k;
        rows.push(ConflictDiffRow {
            local_line_no: Some(ai + 1),
            local_text: a[ai].to_string(),
            local_kind: DiffLineKind::Same,
            remote_line_no: Some(bi + 1),
            remote_text: b[bi].to_string(),
            remote_kind: DiffLineKind::Same,
        });
    }

    rows
}

fn extract_frontmatter_updated(text: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.trim().eq_ignore_ascii_case("updated") {
                let val = v.trim().trim_matches('"').trim_matches('\'').trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn format_local_file_mtime(path: &Path, text: &str) -> Option<String> {
    if let Ok(meta) = fs::metadata(path) {
        if let Ok(modified) = meta.modified() {
            let dt: chrono::DateTime<Local> = modified.into();
            return Some(dt.format("%Y-%m-%d %H:%M:%S").to_string());
        }
    }
    extract_frontmatter_updated(text)
}

fn format_remote_mtime(raw_header: Option<&str>, text: &str) -> Option<String> {
    if let Some(raw) = raw_header {
        let trimmed = raw.trim();
        if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(trimmed) {
            return Some(dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string());
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
            return Some(dt.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string());
        }
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    extract_frontmatter_updated(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    KeepLocal,
    UseRemote,
    KeepBoth,
}

#[derive(Clone, Debug)]
pub struct SyncProgressEvent {
    pub message: String,
    pub done: usize,
    pub total: usize,
    pub is_error: bool,
}

impl SyncProgressEvent {
    pub fn step(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            done: 0,
            total: 0,
            is_error: false,
        }
    }

    pub fn file(message: impl Into<String>, done: usize, total: usize) -> Self {
        Self {
            message: message.into(),
            done,
            total,
            is_error: false,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted: usize,
    pub auto_merged: usize,
    pub conflicts: Vec<SyncConflict>,
    pub changed_files: Vec<String>,
    pub summary: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncHistoryEntry {
    pub timestamp: String,
    pub mode: String,
    pub success: bool,
    pub summary: String,
    #[serde(default)]
    pub uploaded: usize,
    #[serde(default)]
    pub downloaded: usize,
    #[serde(default)]
    pub deleted: usize,
    #[serde(default)]
    pub auto_merged: usize,
    #[serde(default)]
    pub conflicts: usize,
}

const SYNC_HISTORY_MAX_ENTRIES: usize = 30;

fn sync_history_path(vault_root: &Path) -> PathBuf {
    ensure_mid_dir(vault_root).join("sync-history.local.json")
}

/// Load machine-local sync history (never synced via WebDAV/Git because of `*.local.json`).
pub fn load_sync_history(vault_root: &Path) -> Vec<SyncHistoryEntry> {
    let path = sync_history_path(vault_root);
    let Ok(raw) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Prepend a sync run record (newest first, capped at 30 entries) and persist locally.
pub fn append_sync_history(vault_root: &Path, entry: SyncHistoryEntry) -> Vec<SyncHistoryEntry> {
    let mut history = load_sync_history(vault_root);
    history.insert(0, entry);
    if history.len() > SYNC_HISTORY_MAX_ENTRIES {
        history.truncate(SYNC_HISTORY_MAX_ENTRIES);
    }
    let path = sync_history_path(vault_root);
    if let Ok(json) = serde_json::to_string_pretty(&history) {
        let _ = fs::write(path, json);
    }
    history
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
    /// Opaque 32-char lowercase base32 ID when synced via `.mid-e2ee/f/<id>.mide` (empty for plaintext).
    #[serde(default)]
    pub remote_id: String,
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
    run_sync_with_progress(vault_root, cfg, device_name, &|_| {})
}

/// Run synchronization while streaming live phase & per-file progress events to `on_progress`.
pub fn run_sync_with_progress(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    let dev = if device_name.trim().is_empty() {
        "MiD-Device"
    } else {
        device_name.trim()
    };
    match cfg.mode {
        SyncMode::Off => Err("Sync is disabled in Settings".to_string()),
        SyncMode::WebDav => run_webdav_sync(vault_root, cfg, dev, on_progress),
        SyncMode::Git => run_git_sync(vault_root, cfg, dev, on_progress),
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
                let backend = UreqWebDavBackend::new(cfg);
                resolve_webdav_conflict_with_backend(
                    vault_root,
                    cfg,
                    dev,
                    &conflict.rel_path,
                    &resolved_text,
                    &backend,
                )?;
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

/// Safely migrate an encrypted WebDAV remote back to plaintext:
/// 1. Unlocks & syncs encrypted remote first (aborts if passphrase is wrong or conflicts remain).
/// 2. Uploads all local syncable files in plaintext to standard WebDAV paths.
/// 3. Removes `.mid-e2ee/manifest.json` and `.mid-e2ee/f/*.mide`.
pub fn decrypt_webdav_to_plaintext(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
) -> Result<SyncReport, String> {
    decrypt_webdav_to_plaintext_with_progress(vault_root, cfg, device_name, &|_| {})
}

pub fn decrypt_webdav_to_plaintext_with_progress(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    let dev = if device_name.trim().is_empty() {
        "MiD-Device"
    } else {
        device_name.trim()
    };
    let backend = UreqWebDavBackend::new(cfg);
    decrypt_webdav_to_plaintext_with_backend(vault_root, cfg, dev, &backend, on_progress)
}

// =============================================================================
// WebDAV Sync + End-to-End Encryption (built-in pure-Rust HTTP via `ureq`)
// =============================================================================

trait WebDavBackend {
    /// List remote non-collection files under `sub_dir` (empty string for vault root).
    /// Returns map of `rel_path_from_vault_root -> etag`.
    fn propfind(&self, sub_dir: &str, depth: &str) -> Result<BTreeMap<String, String>, String>;
    /// Download raw bytes of `rel_path`. Returns `Ok(None)` on HTTP 404.
    fn get_bytes(&self, rel_path: &str) -> Result<Option<Vec<u8>>, String>;
    /// Upload raw bytes to `rel_path` and return the ETag.
    fn put_bytes(&self, rel_path: &str, data: &[u8], content_type: &str) -> Result<String, String>;
    /// Create a remote collection (directory). Ignores "already exists" (405).
    fn mkcol(&self, dir_path: &str) -> Result<(), String>;
    /// Delete a remote file or empty collection. Ignores 404.
    fn delete(&self, rel_path: &str) -> Result<(), String>;
    /// Optional Last-Modified header lookup (used only when building conflict details).
    fn get_last_modified(&self, _rel_path: &str) -> Option<String> {
        None
    }
}

struct UreqWebDavBackend<'a> {
    cfg: &'a SyncConfig,
    agent: ureq::Agent,
}

const WEBDAV_RETRY_DELAYS_MS: [u64; 3] = [250, 600, 1500];
const WEBDAV_STATE_CHECKPOINT_INTERVAL: usize = 25;

fn normalize_etag(raw: &str) -> String {
    let unescaped = raw.trim().replace("&quot;", "\"").replace("&#34;", "\"");
    let stripped_weak = unescaped
        .strip_prefix("W/")
        .or_else(|| unescaped.strip_prefix("w/"))
        .unwrap_or(&unescaped);
    stripped_weak.trim().trim_matches('"').trim().to_string()
}

fn is_retryable_http_status(code: u16) -> bool {
    matches!(code, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

impl<'a> UreqWebDavBackend<'a> {
    fn new(cfg: &'a SyncConfig) -> Self {
        Self {
            cfg,
            agent: http_agent(12, 45),
        }
    }

    fn apply_auth(&self, req: ureq::Request) -> ureq::Request {
        if !self.cfg.webdav_user.trim().is_empty() || !self.cfg.webdav_password.is_empty() {
            req.set(
                "Authorization",
                &basic_auth_header(self.cfg.webdav_user.trim(), &self.cfg.webdav_password),
            )
        } else {
            req
        }
    }

    /// Execute an HTTP operation with automatic retry & fresh non-pooled connections on transient
    /// transport/EOF errors (critical when tunneling WebDAV through port forwarders like clipboardSync).
    fn run_with_retry<T, F>(&self, mut op: F) -> Result<T, String>
    where
        F: FnMut(&ureq::Agent, bool) -> Result<T, (String, bool)>,
    {
        for attempt in 0..=WEBDAV_RETRY_DELAYS_MS.len() {
            let fresh = attempt > 0;
            let fresh_agent;
            let agent = if fresh {
                fresh_agent = http_agent(12, 45);
                &fresh_agent
            } else {
                &self.agent
            };
            match op(agent, fresh) {
                Ok(val) => return Ok(val),
                Err((msg, retryable)) => {
                    if !retryable || attempt == WEBDAV_RETRY_DELAYS_MS.len() {
                        return Err(msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(
                        WEBDAV_RETRY_DELAYS_MS[attempt],
                    ));
                }
            }
        }
        unreachable!()
    }

    fn head_fingerprint(&self, url: &str) -> Option<String> {
        let req = self.apply_auth(self.agent.head(url));
        let resp = req.call().ok()?;
        let etag = resp
            .header("etag")
            .or_else(|| resp.header("ETag"))
            .map(normalize_etag)
            .filter(|s| !s.is_empty());
        if etag.is_some() {
            return etag;
        }
        let lm = resp
            .header("last-modified")
            .or_else(|| resp.header("Last-Modified"))
            .unwrap_or("")
            .trim();
        let len = resp
            .header("content-length")
            .or_else(|| resp.header("Content-Length"))
            .unwrap_or("")
            .trim();
        if !lm.is_empty() || !len.is_empty() {
            Some(format!("lm:{}|len:{}", lm, len))
        } else {
            None
        }
    }

    fn propfind_once(&self, sub_dir: &str, depth: &str) -> Result<(u16, String), String> {
        let base = webdav_base_url(self.cfg)?;
        let url = if sub_dir.trim().is_empty() {
            format!("{}/", base)
        } else {
            format!("{}/{}/", base, encode_url_path(sub_dir.trim_matches('/')))
        };
        let body = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:getetag/><d:getlastmodified/><d:getcontentlength/><d:resourcetype/></d:prop></d:propfind>"#;

        self.run_with_retry(|agent, fresh| {
            let mut req = self
                .apply_auth(agent.request("PROPFIND", &url))
                .set("Depth", depth)
                .set("Content-Type", "application/xml; charset=utf-8");
            if fresh {
                req = req.set("Connection", "close");
            }
            match req.send_bytes(body.as_bytes()) {
                Ok(resp) => {
                    let code = resp.status();
                    match read_response_string(resp) {
                        Ok(xml) => Ok((code, xml)),
                        Err(e) => Err((e, true)),
                    }
                }
                Err(ureq::Error::Status(code, resp)) => {
                    if is_retryable_http_status(code) {
                        Err((format!("WebDAV PROPFIND returned HTTP {}", code), true))
                    } else {
                        let xml = read_response_string(resp).unwrap_or_default();
                        Ok((code, xml))
                    }
                }
                Err(ureq::Error::Transport(t)) => {
                    Err((format!("WebDAV PROPFIND failed: {}", t), true))
                }
            }
        })
    }
}

impl<'a> WebDavBackend for UreqWebDavBackend<'a> {
    fn propfind(&self, sub_dir: &str, depth: &str) -> Result<BTreeMap<String, String>, String> {
        let base = webdav_base_url(self.cfg)?;
        let (code, xml) = self.propfind_once(sub_dir, depth)?;
        if code == 404 {
            return Ok(BTreeMap::new());
        }
        // Some WebDAV servers (e.g. Jianguoyun / strict Nextcloud) reject `Depth: infinity` with 403.
        // Automatically fall back to recursive `Depth: 1` traversal.
        if code == 403 && depth == "infinity" {
            let mut all_files = BTreeMap::new();
            let mut queue = vec![sub_dir.trim_matches('/').to_string()];
            let mut visited = BTreeSet::new();
            while let Some(dir) = queue.pop() {
                if !visited.insert(dir.clone()) {
                    continue;
                }
                let (c, d_xml) = self.propfind_once(&dir, "1")?;
                if c == 404 {
                    continue;
                }
                if !(200..300).contains(&c) {
                    return Err(format!("WebDAV PROPFIND {} returned HTTP {}", dir, c));
                }
                let (files, subdirs) = parse_propfind_entries(&base, &d_xml);
                all_files.extend(files);
                for sd in subdirs {
                    if sd != dir && !sd.is_empty() && !sd.starts_with(E2EE_DIR) {
                        queue.push(sd);
                    }
                }
            }
            return Ok(all_files);
        }
        if !(200..300).contains(&code) {
            return Err(format!("WebDAV PROPFIND returned HTTP {}", code));
        }
        let (files, _) = parse_propfind_entries(&base, &xml);
        Ok(files)
    }

    fn get_bytes(&self, rel_path: &str) -> Result<Option<Vec<u8>>, String> {
        let base = webdav_base_url(self.cfg)?;
        let url = format!("{}/{}", base, encode_url_path(rel_path));
        self.run_with_retry(|agent, fresh| {
            let mut req = self.apply_auth(agent.get(&url));
            if fresh {
                req = req.set("Connection", "close");
            }
            match req.call() {
                Ok(resp) => match read_response_bytes(resp) {
                    Ok(bytes) => Ok(Some(bytes)),
                    Err(e) => Err((e, true)),
                },
                Err(ureq::Error::Status(404, _)) => Ok(None),
                Err(ureq::Error::Status(code, _)) => Err((
                    format!("WebDAV GET {} returned HTTP {}", rel_path, code),
                    is_retryable_http_status(code),
                )),
                Err(ureq::Error::Transport(t)) => {
                    Err((format!("WebDAV GET {} failed: {}", rel_path, t), true))
                }
            }
        })
    }

    fn put_bytes(
        &self,
        rel_path: &str,
        data: &[u8],
        content_type: &str,
    ) -> Result<String, String> {
        let base = webdav_base_url(self.cfg)?;
        let url = format!("{}/{}", base, encode_url_path(rel_path));
        let etag = self.run_with_retry(|agent, fresh| {
            let mut req = self
                .apply_auth(agent.put(&url))
                .set("Content-Type", content_type);
            if fresh {
                req = req.set("Connection", "close");
            }
            match req.send_bytes(data) {
                Ok(resp) => {
                    let etag = resp
                        .header("etag")
                        .or_else(|| resp.header("ETag"))
                        .map(normalize_etag)
                        .filter(|s| !s.is_empty());
                    Ok(etag)
                }
                Err(ureq::Error::Status(code, _)) => Err((
                    format!("WebDAV PUT {} returned HTTP {}", rel_path, code),
                    is_retryable_http_status(code),
                )),
                Err(ureq::Error::Transport(t)) => {
                    Err((format!("WebDAV PUT {} failed: {}", rel_path, t), true))
                }
            }
        })?;
        Ok(etag
            .or_else(|| self.head_fingerprint(&url))
            .unwrap_or_else(|| fnv1a_hex(data)))
    }

    fn mkcol(&self, dir_path: &str) -> Result<(), String> {
        let base = webdav_base_url(self.cfg)?;
        let url = format!("{}/{}", base, encode_url_path(dir_path.trim_matches('/')));
        let _ = self.apply_auth(self.agent.request("MKCOL", &url)).call();
        Ok(())
    }

    fn delete(&self, rel_path: &str) -> Result<(), String> {
        let base = webdav_base_url(self.cfg)?;
        let url = format!("{}/{}", base, encode_url_path(rel_path.trim_matches('/')));
        self.run_with_retry(|agent, fresh| {
            let mut req = self.apply_auth(agent.delete(&url));
            if fresh {
                req = req.set("Connection", "close");
            }
            match req.call() {
                Ok(_) | Err(ureq::Error::Status(404, _)) => Ok(()),
                Err(ureq::Error::Status(code, _)) => Err((
                    format!("WebDAV DELETE {} returned HTTP {}", rel_path, code),
                    is_retryable_http_status(code),
                )),
                Err(ureq::Error::Transport(t)) => {
                    Err((format!("WebDAV DELETE {} failed: {}", rel_path, t), true))
                }
            }
        })
    }

    fn get_last_modified(&self, rel_path: &str) -> Option<String> {
        let base = webdav_base_url(self.cfg).ok()?;
        let url = format!("{}/{}", base, encode_url_path(rel_path));
        let resp = self.apply_auth(self.agent.head(&url)).call().ok()?;
        resp.header("last-modified")
            .or_else(|| resp.header("Last-Modified"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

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
/// - Non-hidden notes: `.md`, `.markdown`, `.txt` (rejects `.obsidian/`, `.git/`, `.trash/`, and any `.xx` hidden path)
/// - Explicit MiD-only allowlist: `.mid/pins.json`, `.mid/bookmarks.json`, `.mid/chats/*.jsonl`
/// Strictly EXCLUDES `.mid/config.json`, `.mid/sync-state*.json`, `*.local.json`, `.obsidian/`, and all other dotfiles/dotdirs!
pub fn is_syncable_note(rel: &str) -> bool {
    let norm = rel.replace('\\', "/");
    let trimmed = norm.trim_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    if lower == ".mid/pins.json" || lower == ".mid/bookmarks.json" {
        return true;
    }
    if let Some(chat_name) = lower.strip_prefix(".mid/chats/") {
        return !chat_name.is_empty()
            && !chat_name.contains('/')
            && !chat_name.starts_with('.')
            && chat_name.ends_with(".jsonl");
    }
    // Reject ALL other dotfiles and dot-directories (.mid/config.json, .obsidian/, .git/, .trash/, .vscode/, etc.)
    if trimmed.split('/').any(|seg| seg.starts_with('.')) {
        return false;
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

/// Parse all WebDAV PROPFIND responses into `(files: rel_path -> etag, subdirs: Vec<rel_dir>)`.
fn parse_propfind_entries(base_url: &str, xml: &str) -> (BTreeMap<String, String>, Vec<String>) {
    let mut files = BTreeMap::new();
    let mut subdirs = Vec::new();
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
            .trim_matches('/')
            .to_string();

        let is_collection = chunk.to_ascii_lowercase().contains("collection");
        if is_collection {
            if !rel_path.is_empty() {
                subdirs.push(rel_path);
            }
            continue;
        }
        if rel_path.is_empty() {
            continue;
        }
        let mut etag = normalize_etag(extract_xml_tag(chunk, "getetag").unwrap_or(""));
        if etag.is_empty() {
            let lm = extract_xml_tag(chunk, "getlastmodified")
                .unwrap_or("")
                .trim();
            let len = extract_xml_tag(chunk, "getcontentlength")
                .unwrap_or("")
                .trim();
            if !lm.is_empty() || !len.is_empty() {
                etag = format!("lm:{}|len:{}", lm, len);
            }
        }
        files.insert(rel_path, etag);
    }

    (files, subdirs)
}

#[cfg(test)]
fn parse_propfind_xml(base_url: &str, xml: &str) -> BTreeMap<String, String> {
    let (all, _) = parse_propfind_entries(base_url, xml);
    all.into_iter()
        .filter(|(rel, _)| is_syncable_note(rel))
        .collect()
}

fn ensure_remote_parents<B: WebDavBackend>(
    backend: &B,
    rel_path: &str,
    created: &mut BTreeSet<String>,
) {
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
            let _ = backend.mkcol(&accum);
        }
    }
}

fn run_webdav_sync(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    let backend = UreqWebDavBackend::new(cfg);
    run_webdav_sync_with_backend(vault_root, cfg, device_name, &backend, on_progress)
}

fn run_webdav_sync_with_backend<B: WebDavBackend>(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    backend: &B,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    on_progress(SyncProgressEvent::step("Checking WebDAV remote…"));
    // 1. Always inspect `.mid-e2ee/manifest.json` FIRST to prevent split-brain / accidental plaintext leaks!
    let remote_manifest_bytes = backend.get_bytes(E2EE_MANIFEST_PATH)?;

    if !cfg.webdav_e2ee {
        if let Some(bytes) = remote_manifest_bytes {
            let created_by = serde_json::from_slice::<E2eeManifest>(&bytes)
                .ok()
                .map(|m| m.created_by)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "another device".to_string());
            return Err(format!(
                "Remote WebDAV vault is encrypted (enabled by {}). Enable WebDAV E2EE and enter the same passphrase in Settings to continue syncing.",
                created_by
            ));
        }
        return run_plaintext_webdav_sync(vault_root, device_name, backend, on_progress);
    }

    // Encrypted WebDAV sync (`cfg.webdav_e2ee == true`)
    if cfg.webdav_e2ee_passphrase.is_empty() {
        return Err("WebDAV E2EE is enabled, but the encryption passphrase is empty".to_string());
    }

    match remote_manifest_bytes {
        None => migrate_and_init_e2ee_webdav(vault_root, cfg, device_name, backend, on_progress),
        Some(manifest_bytes) => {
            on_progress(SyncProgressEvent::step("Unlocking WebDAV E2EE key…"));
            let manifest: E2eeManifest = serde_json::from_slice(&manifest_bytes)
                .map_err(|e| format!("Corrupted remote E2EE manifest: {}", e))?;
            let keys = E2eeKeys::unlock(&cfg.webdav_e2ee_passphrase, &manifest)?;
            run_encrypted_webdav_sync(vault_root, device_name, backend, &keys, on_progress)
        }
    }
}

/// Phase 1 (Device A) Safe Migration from Plaintext -> E2EE:
/// 1. Pull & merge any existing remote plaintext files first (aborts before touching manifest if conflicts occur).
/// 2. Encrypt and upload all local syncable files under `.mid-e2ee/f/<id>.mide`.
/// 3. Atomically write `.mid-e2ee/manifest.json` (commit point!).
/// 4. Clean up legacy plaintext files that were verified uploaded into `.mid-e2ee/f/`.
fn migrate_and_init_e2ee_webdav<B: WebDavBackend>(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    backend: &B,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    on_progress(SyncProgressEvent::step("Scanning remote files for E2EE migration…"));
    let all_legacy = backend.propfind("", "infinity")?;
    let legacy_syncable: BTreeMap<String, String> = all_legacy
        .iter()
        .filter(|(rel, _)| !rel.starts_with(E2EE_DIR) && is_syncable_note(rel))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    // 1a. If remote already has plaintext files, sync/merge them first so zero edits from Device B are lost!
    let mut pre_report = SyncReport::default();
    if !legacy_syncable.is_empty() {
        on_progress(SyncProgressEvent::step(format!(
            "Pre-syncing {} legacy plaintext file(s)…",
            legacy_syncable.len()
        )));
        pre_report = run_plaintext_webdav_sync(vault_root, device_name, backend, on_progress)?;
        if !pre_report.conflicts.is_empty() {
            pre_report.summary = format!(
                "[{}] Resolve {} conflict(s) before enabling E2EE migration",
                device_name,
                pre_report.conflicts.len()
            );
            return Ok(pre_report);
        }
    }

    // 1b. Create new E2EE manifest & keys, create `.mid-e2ee/f/`, upload all encrypted files
    on_progress(SyncProgressEvent::step("Initializing E2EE keys…"));
    let (keys, mut manifest) = E2eeKeys::create_new(&cfg.webdav_e2ee_passphrase, device_name)?;
    let _ = backend.mkcol(E2EE_DIR);
    let _ = backend.mkcol(E2EE_FILES_DIR);

    let local_files = collect_local_sync_files(vault_root);
    let mut state = load_webdav_state(vault_root, device_name);
    let mut uploaded_rels = BTreeSet::new();
    let mut uploaded_count = 0usize;
    let total = local_files.len();

    for (idx, (rel, local_text)) in local_files.iter().enumerate() {
        on_progress(SyncProgressEvent::file(
            format!("🔒 Encrypting & uploading {}/{}: {}", idx + 1, total, rel),
            idx + 1,
            total,
        ));
        let id = keys.remote_id(rel);
        let blob = keys.encrypt_file(rel, local_text.as_bytes())?;
        let remote_path = keys.remote_rel_path(rel);
        let etag = backend.put_bytes(&remote_path, &blob, "application/octet-stream")?;
        state.files.insert(
            rel.clone(),
            WebDavFileState {
                etag,
                hash: fnv1a_hex(local_text.as_bytes()),
                base_text: local_text.clone(),
                remote_id: id,
            },
        );
        uploaded_rels.insert(rel.clone());
        uploaded_count += 1;
    }

    // 1c. Commit point: upload `.mid-e2ee/manifest.json` AFTER all encrypted files succeeded
    on_progress(SyncProgressEvent::step("Committing E2EE manifest…"));
    let manifest_json = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    backend.put_bytes(E2EE_MANIFEST_PATH, &manifest_json, "application/json")?;

    // 1d. Clean up legacy plaintext files that are now safely encrypted on the server
    let mut cleaned = 0usize;
    let mut all_cleaned = true;
    if !legacy_syncable.is_empty() {
        on_progress(SyncProgressEvent::step(format!(
            "Cleaning {} legacy plaintext remote file(s)…",
            legacy_syncable.len()
        )));
    }
    for legacy_rel in legacy_syncable.keys() {
        if uploaded_rels.contains(legacy_rel) {
            if backend.delete(legacy_rel).is_ok() {
                cleaned += 1;
            } else {
                all_cleaned = false;
            }
        }
    }
    // Also clean plaintext device heartbeats under `.mid/devices/`
    for legacy_rel in all_legacy.keys() {
        if legacy_rel.starts_with(".mid/devices/") {
            let _ = backend.delete(legacy_rel);
        }
    }
    if all_cleaned {
        manifest.legacy_plaintext_cleaned = true;
        if let Ok(updated) = serde_json::to_vec_pretty(&manifest) {
            let _ = backend.put_bytes(E2EE_MANIFEST_PATH, &updated, "application/json");
        }
    }

    save_webdav_state(vault_root, device_name, &state);

    let mut report = SyncReport {
        uploaded: uploaded_count,
        downloaded: pre_report.downloaded,
        deleted: pre_report.deleted,
        auto_merged: pre_report.auto_merged,
        conflicts: Vec::new(),
        changed_files: pre_report.changed_files,
        summary: String::new(),
    };
    report.summary = if cleaned > 0 {
        format!(
            "[{}] WebDAV 🔒 migrated: ↑{} ↓{} (cleaned {} plaintext)",
            device_name, report.uploaded, report.downloaded, cleaned
        )
    } else {
        format!(
            "[{}] WebDAV 🔒 initialized: ↑{} ↓{}",
            device_name, report.uploaded, report.downloaded
        )
    };
    Ok(report)
}

/// Normal E2EE sync & Phase 2 (Device B) join/merge against `.mid-e2ee/f/<id>.mide`.
/// Preserves Device B's pre-migration `base_text` so offline edits during migration 3-way merge cleanly!
fn run_encrypted_webdav_sync<B: WebDavBackend>(
    vault_root: &Path,
    device_name: &str,
    backend: &B,
    keys: &E2eeKeys,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    let _ = backend.mkcol(E2EE_DIR);
    let _ = backend.mkcol(E2EE_FILES_DIR);

    on_progress(SyncProgressEvent::step("Scanning encrypted WebDAV remote…"));
    // Single `Depth: 1` PROPFIND on `.mid-e2ee/f/` works on every WebDAV server!
    let raw_remote = backend.propfind(E2EE_FILES_DIR, "1")?;
    let mut remote_ids: BTreeMap<String, String> = BTreeMap::new();
    let prefix = format!("{}/", E2EE_FILES_DIR);
    for (path, etag) in raw_remote {
        if let Some(fname) = path.strip_prefix(&prefix) {
            if let Some(id) = fname.strip_suffix(".mide") {
                if !id.is_empty() && !id.contains('/') {
                    remote_ids.insert(id.to_string(), etag);
                }
            }
        }
    }

    let local_files = collect_local_sync_files(vault_root);
    let mut state = load_webdav_state(vault_root, device_name);
    state.files.retain(|rel, _| is_syncable_note(rel));
    // Never fetch or overwrite `.mid/config.json` even if an older client previously uploaded it.
    remote_ids.remove(&keys.remote_id(".mid/config.json"));
    let mut report = SyncReport::default();

    // Map deterministic remote_id -> local rel_path (covers both fresh local files & pre-migration state!)
    let mut id_to_rel: BTreeMap<String, String> = BTreeMap::new();
    for rel in state.files.keys() {
        id_to_rel.insert(keys.remote_id(rel), rel.clone());
    }
    for rel in local_files.keys() {
        id_to_rel.insert(keys.remote_id(rel), rel.clone());
    }

    let mut all_ids: BTreeSet<String> = BTreeSet::new();
    all_ids.extend(remote_ids.keys().cloned());
    all_ids.extend(id_to_rel.keys().cloned());

    let total = all_ids.len();
    on_progress(SyncProgressEvent::step(format!(
        "Comparing {} encrypted item(s) ({} local, {} remote)…",
        total,
        local_files.len(),
        remote_ids.len()
    )));

    let mut dirty_state = 0usize;
    let loop_res: Result<(), String> = (|| {
        for (idx, id) in all_ids.into_iter().enumerate() {
            let rel_opt = id_to_rel.get(&id).cloned();
            let local_opt = rel_opt.as_ref().and_then(|r| local_files.get(r));
            let remote_etag_opt = remote_ids.get(&id);
            let prev_opt = rel_opt.as_ref().and_then(|r| state.files.get(r)).cloned();

            match (local_opt, remote_etag_opt) {
                // Only exists locally: either a brand-new local file OR remotely deleted since last E2EE sync!
                (Some(local_text), None) => {
                    let rel = rel_opt.unwrap();
                    let local_hash = fnv1a_hex(local_text.as_bytes());
                    let deleted_remotely = prev_opt.as_ref().is_some_and(|p| {
                        p.remote_id == id && p.hash == local_hash
                    });
                    if deleted_remotely {
                        on_progress(SyncProgressEvent::file(
                            format!("🗑 {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        let abs = vault_root.join(&rel);
                        if abs.exists() {
                            let _ = fs::remove_file(&abs);
                        }
                        state.files.remove(&rel);
                        dirty_state += 1;
                        report.deleted += 1;
                        report.changed_files.push(rel);
                    } else {
                        on_progress(SyncProgressEvent::file(
                            format!("↑ {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        let blob = keys.encrypt_file(&rel, local_text.as_bytes())?;
                        let remote_path = keys.remote_rel_path(&rel);
                        let etag =
                            backend.put_bytes(&remote_path, &blob, "application/octet-stream")?;
                        state.files.insert(
                            rel,
                            WebDavFileState {
                                etag,
                                hash: local_hash,
                                base_text: local_text.clone(),
                                remote_id: id,
                            },
                        );
                        dirty_state += 1;
                        report.uploaded += 1;
                    }
                }
                // Only exists remotely: either a new remote file OR locally deleted since last E2EE sync!
                (None, Some(remote_etag)) => {
                    let remote_path = format!("{}/{}.mide", E2EE_FILES_DIR, id);
                    let deleted_locally_and_remote_unchanged = prev_opt.as_ref().is_some_and(|p| {
                        p.remote_id == id
                            && !p.etag.is_empty()
                            && !remote_etag.is_empty()
                            && p.etag == *remote_etag
                    });
                    if deleted_locally_and_remote_unchanged {
                        let rel = rel_opt.unwrap();
                        on_progress(SyncProgressEvent::file(
                            format!("🗑 {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        backend.delete(&remote_path)?;
                        state.files.remove(&rel);
                        dirty_state += 1;
                        report.deleted += 1;
                        continue;
                    }

                    on_progress(SyncProgressEvent::file(
                        format!("↓ {}/{}: decrypting remote item…", idx + 1, total),
                        idx + 1,
                        total,
                    ));
                    let Some(blob) = backend.get_bytes(&remote_path)? else {
                        continue;
                    };
                    let (rel, plain_bytes) = keys.decrypt_file(&id, &blob)?;
                    if !is_syncable_note(&rel) {
                        continue;
                    }
                    let remote_text = String::from_utf8(plain_bytes)
                        .map_err(|_| format!("Non-UTF8 decrypted content for '{}'", rel))?;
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
                            remote_id: id,
                        },
                    );
                    dirty_state += 1;
                    report.downloaded += 1;
                    on_progress(SyncProgressEvent::file(
                        format!("↓ {}/{}: {}", idx + 1, total, rel),
                        idx + 1,
                        total,
                    ));
                    report.changed_files.push(rel);
                }
                // Exists on both sides
                (Some(local_text), Some(remote_etag)) => {
                    let rel = rel_opt.unwrap();
                    let local_hash = fnv1a_hex(local_text.as_bytes());
                    let local_changed = prev_opt
                        .as_ref()
                        .map(|p| p.hash != local_hash)
                        .unwrap_or(true);
                    let remote_changed = prev_opt
                        .as_ref()
                        .map(|p| {
                            p.remote_id != id
                                || p.etag.is_empty()
                                || remote_etag.is_empty()
                                || p.etag != *remote_etag
                        })
                        .unwrap_or(true);

                    if !local_changed && !remote_changed {
                        if (idx + 1) % 100 == 0 {
                            on_progress(SyncProgressEvent::file(
                                format!("Checking {}/{}…", idx + 1, total),
                                idx + 1,
                                total,
                            ));
                        }
                        continue;
                    }
                    if local_changed && !remote_changed {
                        on_progress(SyncProgressEvent::file(
                            format!("↑ {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        let blob = keys.encrypt_file(&rel, local_text.as_bytes())?;
                        let remote_path = keys.remote_rel_path(&rel);
                        let etag =
                            backend.put_bytes(&remote_path, &blob, "application/octet-stream")?;
                        state.files.insert(
                            rel,
                            WebDavFileState {
                                etag,
                                hash: local_hash,
                                base_text: local_text.clone(),
                                remote_id: id,
                            },
                        );
                        dirty_state += 1;
                        report.uploaded += 1;
                        if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                            save_webdav_state(vault_root, device_name, &state);
                            dirty_state = 0;
                        }
                        continue;
                    }

                    // Remote changed (or Device B's first encrypted sync after migration): download & decrypt
                    if (idx + 1) % 25 == 0 || report.downloaded == 0 {
                        on_progress(SyncProgressEvent::file(
                            format!("↓ {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                    }
                    let remote_path = format!("{}/{}.mide", E2EE_FILES_DIR, id);
                    let Some(blob) = backend.get_bytes(&remote_path)? else {
                        continue;
                    };
                    let (_dec_rel, plain_bytes) = keys.decrypt_file(&id, &blob)?;
                    let remote_text = String::from_utf8(plain_bytes)
                        .map_err(|_| format!("Non-UTF8 decrypted content for '{}'", rel))?;

                    if remote_text == *local_text {
                        state.files.insert(
                            rel,
                            WebDavFileState {
                                etag: remote_etag.clone(),
                                hash: local_hash,
                                base_text: local_text.clone(),
                                remote_id: id,
                            },
                        );
                        dirty_state += 1;
                        if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                            save_webdav_state(vault_root, device_name, &state);
                            dirty_state = 0;
                        }
                        continue;
                    }

                    if !local_changed {
                        let abs = vault_root.join(&rel);
                        fs::write(&abs, &remote_text).map_err(|e| e.to_string())?;
                        state.files.insert(
                            rel.clone(),
                            WebDavFileState {
                                etag: remote_etag.clone(),
                                hash: fnv1a_hex(remote_text.as_bytes()),
                                base_text: remote_text,
                                remote_id: id,
                            },
                        );
                        dirty_state += 1;
                        report.downloaded += 1;
                        report.changed_files.push(rel);
                        if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                            save_webdav_state(vault_root, device_name, &state);
                            dirty_state = 0;
                        }
                        continue;
                    }

                    // Both sides changed (or B had offline edit during A's migration): 3-way merge using local `base_text`!
                    let base_text = prev_opt
                        .as_ref()
                        .map(|p| p.base_text.as_str())
                        .unwrap_or("");
                    match try_auto_merge_3way(base_text, local_text, &remote_text) {
                        Ok(merged) => {
                            let local_was_unchanged_by_merge = merged == *local_text;
                            if !local_was_unchanged_by_merge {
                                let abs = vault_root.join(&rel);
                                fs::write(&abs, &merged).map_err(|e| e.to_string())?;
                                report.changed_files.push(rel.clone());
                            }
                            let blob = keys.encrypt_file(&rel, merged.as_bytes())?;
                            let etag = backend.put_bytes(
                                &remote_path,
                                &blob,
                                "application/octet-stream",
                            )?;
                            state.files.insert(
                                rel,
                                WebDavFileState {
                                    etag,
                                    hash: fnv1a_hex(merged.as_bytes()),
                                    base_text: merged,
                                    remote_id: id,
                                },
                            );
                            dirty_state += 1;
                            if local_was_unchanged_by_merge {
                                report.uploaded += 1;
                            } else {
                                report.auto_merged += 1;
                            }
                        }
                        Err(()) => {
                            let local_modified =
                                format_local_file_mtime(&vault_root.join(&rel), local_text);
                            let remote_lm = backend.get_last_modified(&remote_path);
                            let remote_modified =
                                format_remote_mtime(remote_lm.as_deref(), &remote_text);
                            report.conflicts.push(SyncConflict {
                                rel_path: rel,
                                local_text: local_text.clone(),
                                remote_text,
                                base_text: base_text.to_string(),
                                local_modified,
                                remote_modified,
                                source: ConflictSource::WebDav,
                            });
                        }
                    }
                }
                (None, None) => {
                    if let Some(rel) = rel_opt {
                        if state.files.remove(&rel).is_some() {
                            dirty_state += 1;
                        }
                    }
                }
            }

            if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                save_webdav_state(vault_root, device_name, &state);
                dirty_state = 0;
            }
        }
        Ok(())
    })();

    if dirty_state > 0 || loop_res.is_ok() {
        save_webdav_state(vault_root, device_name, &state);
    }
    loop_res?;
    report.summary = if report.deleted > 0 {
        format!(
            "[{}] WebDAV 🔒: ↑{} ↓{} 🗑{} ⚡{} ⚠{}",
            device_name,
            report.uploaded,
            report.downloaded,
            report.deleted,
            report.auto_merged,
            report.conflicts.len()
        )
    } else {
        format!(
            "[{}] WebDAV 🔒: ↑{} ↓{} ⚡{} ⚠{}",
            device_name,
            report.uploaded,
            report.downloaded,
            report.auto_merged,
            report.conflicts.len()
        )
    };
    Ok(report)
}

fn resolve_webdav_conflict_with_backend<B: WebDavBackend>(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    rel_path: &str,
    resolved_text: &str,
    backend: &B,
) -> Result<(), String> {
    let mut state = load_webdav_state(vault_root, device_name);
    if cfg.webdav_e2ee {
        let Some(manifest_bytes) = backend.get_bytes(E2EE_MANIFEST_PATH)? else {
            return Err("Remote E2EE manifest not found while resolving conflict".to_string());
        };
        let manifest: E2eeManifest = serde_json::from_slice(&manifest_bytes)
            .map_err(|e| format!("Corrupted remote E2EE manifest: {}", e))?;
        let keys = E2eeKeys::unlock(&cfg.webdav_e2ee_passphrase, &manifest)?;
        let id = keys.remote_id(rel_path);
        let blob = keys.encrypt_file(rel_path, resolved_text.as_bytes())?;
        let etag = backend.put_bytes(
            &keys.remote_rel_path(rel_path),
            &blob,
            "application/octet-stream",
        )?;
        state.files.insert(
            rel_path.to_string(),
            WebDavFileState {
                etag,
                hash: fnv1a_hex(resolved_text.as_bytes()),
                base_text: resolved_text.to_string(),
                remote_id: id,
            },
        );
    } else {
        let mut created = BTreeSet::new();
        ensure_remote_parents(backend, rel_path, &mut created);
        let etag = backend.put_bytes(
            rel_path,
            resolved_text.as_bytes(),
            "text/plain; charset=utf-8",
        )?;
        state.files.insert(
            rel_path.to_string(),
            WebDavFileState {
                etag,
                hash: fnv1a_hex(resolved_text.as_bytes()),
                base_text: resolved_text.to_string(),
                remote_id: String::new(),
            },
        );
    }
    save_webdav_state(vault_root, device_name, &state);
    Ok(())
}

fn decrypt_webdav_to_plaintext_with_backend<B: WebDavBackend>(
    vault_root: &Path,
    cfg: &SyncConfig,
    device_name: &str,
    backend: &B,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    on_progress(SyncProgressEvent::step("Checking encrypted WebDAV manifest…"));
    let Some(manifest_bytes) = backend.get_bytes(E2EE_MANIFEST_PATH)? else {
        return Err("Remote WebDAV vault is already in plaintext mode".to_string());
    };
    let manifest: E2eeManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("Corrupted remote E2EE manifest: {}", e))?;
    let keys = E2eeKeys::unlock(&cfg.webdav_e2ee_passphrase, &manifest)?;

    // 1. Sync latest encrypted changes first so nothing is lost
    let pre = run_encrypted_webdav_sync(vault_root, device_name, backend, &keys, on_progress)?;
    if !pre.conflicts.is_empty() {
        return Err(format!(
            "Resolve {} conflict(s) before decrypting remote vault back to plaintext",
            pre.conflicts.len()
        ));
    }

    // 2. Upload all local syncable files in plaintext
    let local_files = collect_local_sync_files(vault_root);
    let total = local_files.len();
    let mut state = WebDavSyncState::default();
    let mut created_dirs = BTreeSet::new();
    let mut uploaded = 0usize;
    for (idx, (rel, local_text)) in local_files.iter().enumerate() {
        on_progress(SyncProgressEvent::file(
            format!("🔓 Uploading plaintext {}/{}: {}", idx + 1, total, rel),
            idx + 1,
            total,
        ));
        ensure_remote_parents(backend, rel, &mut created_dirs);
        let etag = backend.put_bytes(
            rel,
            local_text.as_bytes(),
            "text/plain; charset=utf-8",
        )?;
        state.files.insert(
            rel.clone(),
            WebDavFileState {
                etag,
                hash: fnv1a_hex(local_text.as_bytes()),
                base_text: local_text.clone(),
                remote_id: String::new(),
            },
        );
        uploaded += 1;
    }

    // 3. Remove encrypted `.mid-e2ee/` manifest and ciphertext blobs
    on_progress(SyncProgressEvent::step("Removing encrypted .mid-e2ee/ blobs…"));
    let enc_files = backend.propfind(E2EE_FILES_DIR, "1").unwrap_or_default();
    for enc_path in enc_files.keys() {
        let _ = backend.delete(enc_path);
    }
    backend.delete(E2EE_MANIFEST_PATH)?;
    let _ = backend.delete(E2EE_FILES_DIR);
    let _ = backend.delete(E2EE_DIR);

    save_webdav_state(vault_root, device_name, &state);
    Ok(SyncReport {
        uploaded,
        downloaded: pre.downloaded,
        deleted: pre.deleted,
        auto_merged: pre.auto_merged,
        conflicts: Vec::new(),
        changed_files: pre.changed_files,
        summary: format!(
            "[{}] WebDAV decrypted to plaintext: ↑{} ↓{}",
            device_name, uploaded, pre.downloaded
        ),
    })
}

fn run_plaintext_webdav_sync<B: WebDavBackend>(
    vault_root: &Path,
    device_name: &str,
    backend: &B,
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    on_progress(SyncProgressEvent::step("Scanning WebDAV remote directory…"));
    let raw_remote = backend.propfind("", "infinity")?;
    let remote_files: BTreeMap<String, String> = raw_remote
        .into_iter()
        .filter(|(rel, _)| !rel.starts_with(E2EE_DIR) && is_syncable_note(rel))
        .collect();
    let local_files = collect_local_sync_files(vault_root);
    let mut state = load_webdav_state(vault_root, device_name);
    state.files.retain(|rel, _| is_syncable_note(rel));
    let mut created_dirs = BTreeSet::new();
    let mut report = SyncReport::default();

    let mut all_paths: BTreeSet<String> = BTreeSet::new();
    all_paths.extend(local_files.keys().cloned());
    all_paths.extend(remote_files.keys().cloned());
    all_paths.extend(state.files.keys().cloned());

    let total = all_paths.len();
    on_progress(SyncProgressEvent::step(format!(
        "Comparing {} file(s) ({} local, {} remote)…",
        total,
        local_files.len(),
        remote_files.len()
    )));

    let mut dirty_state = 0usize;
    let loop_res: Result<(), String> = (|| {
        for (idx, rel) in all_paths.into_iter().enumerate() {
            let local_opt = local_files.get(&rel);
            let remote_etag_opt = remote_files.get(&rel);
            let prev_opt = state.files.get(&rel).cloned();

            match (local_opt, remote_etag_opt) {
                // Only exists locally: either new local file OR remotely deleted since last sync!
                (Some(local_text), None) => {
                    let local_hash = fnv1a_hex(local_text.as_bytes());
                    let deleted_remotely = prev_opt
                        .as_ref()
                        .is_some_and(|p| p.remote_id.is_empty() && p.hash == local_hash);
                    if deleted_remotely {
                        on_progress(SyncProgressEvent::file(
                            format!("🗑 {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        let abs = vault_root.join(&rel);
                        if abs.exists() {
                            let _ = fs::remove_file(&abs);
                        }
                        state.files.remove(&rel);
                        dirty_state += 1;
                        report.deleted += 1;
                        report.changed_files.push(rel);
                    } else {
                        on_progress(SyncProgressEvent::file(
                            format!("↑ {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        ensure_remote_parents(backend, &rel, &mut created_dirs);
                        let etag = backend.put_bytes(
                            &rel,
                            local_text.as_bytes(),
                            "text/plain; charset=utf-8",
                        )?;
                        state.files.insert(
                            rel.clone(),
                            WebDavFileState {
                                etag,
                                hash: local_hash,
                                base_text: local_text.clone(),
                                remote_id: String::new(),
                            },
                        );
                        dirty_state += 1;
                        report.uploaded += 1;
                    }
                }
                // Only exists remotely: either new remote file OR locally deleted since last sync!
                (None, Some(remote_etag)) => {
                    let deleted_locally_and_remote_unchanged = prev_opt.as_ref().is_some_and(|p| {
                        p.remote_id.is_empty()
                            && !p.etag.is_empty()
                            && !remote_etag.is_empty()
                            && p.etag == *remote_etag
                    });
                    if deleted_locally_and_remote_unchanged {
                        on_progress(SyncProgressEvent::file(
                            format!("🗑 {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        backend.delete(&rel)?;
                        state.files.remove(&rel);
                        dirty_state += 1;
                        report.deleted += 1;
                        continue;
                    }

                    on_progress(SyncProgressEvent::file(
                        format!("↓ {}/{}: {}", idx + 1, total, rel),
                        idx + 1,
                        total,
                    ));
                    let Some(bytes) = backend.get_bytes(&rel)? else {
                        continue;
                    };
                    let remote_text = String::from_utf8_lossy(&bytes).to_string();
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
                            remote_id: String::new(),
                        },
                    );
                    dirty_state += 1;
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
                        .map(|p| {
                            p.etag.is_empty() || remote_etag.is_empty() || p.etag != *remote_etag
                        })
                        .unwrap_or(true);

                    if !local_changed && !remote_changed {
                        if (idx + 1) % 100 == 0 {
                            on_progress(SyncProgressEvent::file(
                                format!("Checking {}/{}…", idx + 1, total),
                                idx + 1,
                                total,
                            ));
                        }
                        continue;
                    }
                    if local_changed && !remote_changed {
                        on_progress(SyncProgressEvent::file(
                            format!("↑ {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                        ensure_remote_parents(backend, &rel, &mut created_dirs);
                        let etag = backend.put_bytes(
                            &rel,
                            local_text.as_bytes(),
                            "text/plain; charset=utf-8",
                        )?;
                        state.files.insert(
                            rel.clone(),
                            WebDavFileState {
                                etag,
                                hash: local_hash,
                                base_text: local_text.clone(),
                                remote_id: String::new(),
                            },
                        );
                        dirty_state += 1;
                        report.uploaded += 1;
                        if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                            save_webdav_state(vault_root, device_name, &state);
                            dirty_state = 0;
                        }
                        continue;
                    }

                    // Remote changed (or first sync): fetch remote text
                    if (idx + 1) % 25 == 0 || report.downloaded == 0 {
                        on_progress(SyncProgressEvent::file(
                            format!("↓ {}/{}: {}", idx + 1, total, rel),
                            idx + 1,
                            total,
                        ));
                    }
                    let Some(bytes) = backend.get_bytes(&rel)? else {
                        continue;
                    };
                    let remote_text = String::from_utf8_lossy(&bytes).to_string();
                    if remote_text == *local_text {
                        state.files.insert(
                            rel.clone(),
                            WebDavFileState {
                                etag: remote_etag.clone(),
                                hash: local_hash,
                                base_text: local_text.clone(),
                                remote_id: String::new(),
                            },
                        );
                        dirty_state += 1;
                        if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                            save_webdav_state(vault_root, device_name, &state);
                            dirty_state = 0;
                        }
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
                                remote_id: String::new(),
                            },
                        );
                        dirty_state += 1;
                        report.downloaded += 1;
                        report.changed_files.push(rel);
                        if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                            save_webdav_state(vault_root, device_name, &state);
                            dirty_state = 0;
                        }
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
                            ensure_remote_parents(backend, &rel, &mut created_dirs);
                            let etag = backend.put_bytes(
                                &rel,
                                merged.as_bytes(),
                                "text/plain; charset=utf-8",
                            )?;
                            state.files.insert(
                                rel.clone(),
                                WebDavFileState {
                                    etag,
                                    hash: fnv1a_hex(merged.as_bytes()),
                                    base_text: merged,
                                    remote_id: String::new(),
                                },
                            );
                            dirty_state += 1;
                            report.auto_merged += 1;
                            report.changed_files.push(rel);
                        }
                        Err(()) => {
                            let local_modified =
                                format_local_file_mtime(&vault_root.join(&rel), local_text);
                            let remote_lm = backend.get_last_modified(&rel);
                            let remote_modified =
                                format_remote_mtime(remote_lm.as_deref(), &remote_text);
                            report.conflicts.push(SyncConflict {
                                rel_path: rel,
                                local_text: local_text.clone(),
                                remote_text,
                                base_text: base_text.to_string(),
                                local_modified,
                                remote_modified,
                                source: ConflictSource::WebDav,
                            });
                        }
                    }
                }
                (None, None) => {
                    if state.files.remove(&rel).is_some() {
                        dirty_state += 1;
                    }
                }
            }

            if dirty_state >= WEBDAV_STATE_CHECKPOINT_INTERVAL {
                save_webdav_state(vault_root, device_name, &state);
                dirty_state = 0;
            }
        }
        Ok(())
    })();

    if dirty_state > 0 || loop_res.is_ok() {
        save_webdav_state(vault_root, device_name, &state);
    }
    loop_res?;
    // Upload lightweight device heartbeat `.mid/devices/<slug>.json` so other machines can see who last synced
    let slug = sanitize_device_slug(device_name);
    let device_rel = format!(".mid/devices/{}.json", slug);
    let heartbeat = serde_json::json!({
        "device_name": device_name,
        "last_sync": Local::now().to_rfc3339(),
    })
    .to_string();
    ensure_remote_parents(backend, &device_rel, &mut created_dirs);
    let _ = backend.put_bytes(&device_rel, heartbeat.as_bytes(), "application/json");

    report.summary = if report.deleted > 0 {
        format!(
            "[{}] WebDAV: ↑{} ↓{} 🗑{} ⚡{} ⚠{}",
            device_name,
            report.uploaded,
            report.downloaded,
            report.deleted,
            report.auto_merged,
            report.conflicts.len()
        )
    } else {
        format!(
            "[{}] WebDAV: ↑{} ↓{} ⚡{} ⚠{}",
            device_name,
            report.uploaded,
            report.downloaded,
            report.auto_merged,
            report.conflicts.len()
        )
    };
    Ok(report)
}

// =============================================================================
// Git Sync Implementation (uses system `git`)
// =============================================================================

fn run_git(vault_root: &Path, args: &[&str]) -> Result<String, String> {
    let output = no_window_command("git")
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
    on_progress: &dyn Fn(SyncProgressEvent),
) -> Result<SyncReport, String> {
    let mut report = SyncReport::default();
    let _ = ensure_mid_dir(vault_root);

    on_progress(SyncProgressEvent::step("Checking local Git repository…"));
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
        let count = status.lines().count();
        on_progress(SyncProgressEvent::step(format!(
            "Committing {} local change(s)…",
            count
        )));
        let _ = run_git(vault_root, &["add", "-A"]);
        let commit_msg = format!("MiD sync ({})", device_name);
        let _ = run_git(vault_root, &["commit", "-m", &commit_msg]);
        report.uploaded += count;
    }

    // 2. Pull if a remote exists
    let remotes = run_git(vault_root, &["remote"]).unwrap_or_default();
    if !remotes.trim().is_empty() {
        on_progress(SyncProgressEvent::step("Pulling from Git remote…"));
        let pull_res = run_git(vault_root, &["pull", "--no-rebase"]);
        if pull_res.is_err() {
            on_progress(SyncProgressEvent::step("Resolving Git merge differences…"));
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
                        let local_modified =
                            format_local_file_mtime(&vault_root.join(rel), &local_text);
                        let git_remote_ts = run_git(
                            vault_root,
                            &["log", "-1", "--format=%cI", "FETCH_HEAD", "--", rel],
                        )
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                        let remote_modified =
                            format_remote_mtime(git_remote_ts.as_deref(), &remote_text);
                        report.conflicts.push(SyncConflict {
                            rel_path: rel.to_string(),
                            local_text,
                            remote_text,
                            base_text,
                            local_modified,
                            remote_modified,
                            source: ConflictSource::Git,
                        });
                    }
                }
            }
            if report.conflicts.is_empty() {
                on_progress(SyncProgressEvent::step("Pushing merged commits to Git remote…"));
                let merge_msg = format!("MiD auto-merge ({})", device_name);
                let _ = run_git(vault_root, &["commit", "-m", &merge_msg]);
                let _ = git_push_if_remote(vault_root, cfg);
            }
        } else {
            // Clean pull -> push local commits
            on_progress(SyncProgressEvent::step("Pushing commits to Git remote…"));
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
        // Explicit MiD allowlist
        assert!(is_syncable_note(".mid/pins.json"));
        assert!(is_syncable_note(".mid/bookmarks.json"));
        assert!(is_syncable_note(".mid/chats/20261223-014500-ab12.jsonl"));
        assert!(is_syncable_note("Notes/plan.md"));
        // Excluded MiD machine-local files
        assert!(!is_syncable_note(".mid/config.json"));
        assert!(!is_syncable_note(".mid/sync-state.mbp.json"));
        assert!(!is_syncable_note(".mid/sync-history.local.json"));
        assert!(!is_syncable_note(".mid/secrets.local.json"));
        assert!(!is_syncable_note(".mid/.gitignore"));
        assert!(!is_syncable_note(".mid/chats/.hidden.jsonl"));
        // Excluded other dotfiles / dotdirs (.obsidian, .git, .trash, etc.)
        assert!(!is_syncable_note(".obsidian/workspace.json"));
        assert!(!is_syncable_note(".obsidian/plugins/demo/README.md"));
        assert!(!is_syncable_note(".trash/deleted.md"));
        assert!(!is_syncable_note(".git/COMMIT_EDITMSG.txt"));
        assert!(!is_syncable_note("Notes/.hidden.md"));
    }

    #[test]
    fn computes_aligned_side_by_side_conflict_diff() {
        let local = "line 1\nlocal line 2\nline 3\nonly local\n";
        let remote = "line 1\nremote line 2\nline 3\nonly remote 1\nonly remote 2\n";
        let rows = compute_side_by_side_diff(local, remote);
        assert_eq!(rows[0].local_kind, DiffLineKind::Same);
        assert_eq!(rows[1].local_kind, DiffLineKind::Changed);
        assert_eq!(rows[1].local_text, "local line 2");
        assert_eq!(rows[1].remote_text, "remote line 2");
        assert_eq!(rows[2].local_kind, DiffLineKind::Same);
        assert_eq!(rows[3].local_kind, DiffLineKind::Changed);
        assert_eq!(rows[4].local_line_no, None);
        assert_eq!(rows[4].remote_kind, DiffLineKind::Added);
    }

    struct MemoryWebDavBackend {
        files: std::sync::Mutex<BTreeMap<String, (Vec<u8>, String)>>,
        seq: std::sync::atomic::AtomicU64,
    }

    impl MemoryWebDavBackend {
        fn new() -> Self {
            Self {
                files: std::sync::Mutex::new(BTreeMap::new()),
                seq: std::sync::atomic::AtomicU64::new(1),
            }
        }

        fn keys(&self) -> Vec<String> {
            self.files.lock().unwrap().keys().cloned().collect()
        }
    }

    impl WebDavBackend for MemoryWebDavBackend {
        fn propfind(&self, sub_dir: &str, depth: &str) -> Result<BTreeMap<String, String>, String> {
            let guard = self.files.lock().unwrap();
            let prefix = sub_dir.trim_matches('/');
            let mut out = BTreeMap::new();
            for (k, (_, etag)) in guard.iter() {
                if prefix.is_empty() {
                    if depth == "1" && k.contains('/') {
                        continue;
                    }
                    out.insert(k.clone(), etag.clone());
                } else if let Some(rest) = k.strip_prefix(&format!("{}/", prefix)) {
                    if depth == "1" && rest.contains('/') {
                        continue;
                    }
                    out.insert(k.clone(), etag.clone());
                }
            }
            Ok(out)
        }

        fn get_bytes(&self, rel_path: &str) -> Result<Option<Vec<u8>>, String> {
            let key = rel_path.trim_matches('/');
            Ok(self
                .files
                .lock()
                .unwrap()
                .get(key)
                .map(|(data, _)| data.clone()))
        }

        fn put_bytes(
            &self,
            rel_path: &str,
            data: &[u8],
            _content_type: &str,
        ) -> Result<String, String> {
            let key = rel_path.trim_matches('/').to_string();
            let n = self.seq.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let etag = format!("etag-{}", n);
            self.files
                .lock()
                .unwrap()
                .insert(key, (data.to_vec(), etag.clone()));
            Ok(etag)
        }

        fn mkcol(&self, _dir_path: &str) -> Result<(), String> {
            Ok(())
        }

        fn delete(&self, rel_path: &str) -> Result<(), String> {
            let key = rel_path.trim_matches('/');
            self.files.lock().unwrap().remove(key);
            Ok(())
        }
    }

    #[test]
    fn e2ee_ab_migration_blocks_plaintext_split_brain_and_merges_offline_edits() {
        let root = std::env::temp_dir().join(format!("mid_e2ee_ab_{}", uuid::Uuid::new_v4()));
        let vault_a = root.join("device_a");
        let vault_b = root.join("device_b");
        fs::create_dir_all(vault_a.join("日记")).unwrap();
        fs::create_dir_all(vault_b.join("日记")).unwrap();

        // 0. Both A and B start synced in plaintext mode
        fs::write(
            vault_a.join("日记/2026-12-23.md"),
            "line 1\nline 2\nline 3\nline 4\n",
        )
        .unwrap();
        let server = MemoryWebDavBackend::new();
        let plain_cfg = SyncConfig {
            mode: SyncMode::WebDav,
            webdav_url: "https://dav.example.com/vault".to_string(),
            webdav_e2ee: false,
            ..Default::default()
        };
        run_webdav_sync_with_backend(&vault_a, &plain_cfg, "MacBook-A", &server, &|_| {}).unwrap();
        run_webdav_sync_with_backend(&vault_b, &plain_cfg, "Linux-B", &server, &|_| {}).unwrap();
        assert_eq!(
            fs::read_to_string(vault_b.join("日记/2026-12-23.md")).unwrap(),
            "line 1\nline 2\nline 3\nline 4\n"
        );

        // 1. Offline concurrent edits BEFORE migration:
        //    - A edits line 1 AND enables E2EE migration
        //    - B edits line 4 offline while still in plaintext mode!
        fs::write(
            vault_a.join("日记/2026-12-23.md"),
            "line 1 FROM-A\nline 2\nline 3\nline 4\n",
        )
        .unwrap();
        fs::write(
            vault_b.join("日记/2026-12-23.md"),
            "line 1\nline 2\nline 3\nline 4 FROM-B\n",
        )
        .unwrap();

        let e2ee_cfg = SyncConfig {
            mode: SyncMode::WebDav,
            webdav_url: "https://dav.example.com/vault".to_string(),
            webdav_e2ee: true,
            webdav_e2ee_passphrase: "top-secret-vault-pass".to_string(),
            ..Default::default()
        };
        let progress_events = std::sync::Mutex::new(Vec::<SyncProgressEvent>::new());
        let mig_report = run_webdav_sync_with_backend(
            &vault_a,
            &e2ee_cfg,
            "MacBook-A",
            &server,
            &|ev| progress_events.lock().unwrap().push(ev),
        )
        .unwrap();
        assert!(mig_report.uploaded >= 1);
        assert!(!progress_events.lock().unwrap().is_empty());

        // Server must now ONLY have `.mid-e2ee/manifest.json` + `.mid-e2ee/f/*.mide` — ZERO plaintext names!
        let server_keys = server.keys();
        assert!(server_keys.iter().any(|k| k == E2EE_MANIFEST_PATH));
        assert!(server_keys.iter().all(|k| k.starts_with(E2EE_DIR)));
        assert!(!server_keys.iter().any(|k| k.contains("日记") || k.ends_with(".md")));

        // 2. Device B still in plaintext mode tries to sync -> MUST BE BLOCKED (zero split-brain / zero leak!)
        let blocked =
            run_webdav_sync_with_backend(&vault_b, &plain_cfg, "Linux-B", &server, &|_| {});
        assert!(blocked.is_err());
        assert!(blocked.unwrap_err().contains("MacBook-A"));
        assert!(server.keys().iter().all(|k| k.starts_with(E2EE_DIR)));

        // 3. Device B enters wrong passphrase -> MUST BE BLOCKED cleanly
        let wrong_cfg = SyncConfig {
            webdav_e2ee_passphrase: "wrong-pass".to_string(),
            ..e2ee_cfg.clone()
        };
        assert!(
            run_webdav_sync_with_backend(&vault_b, &wrong_cfg, "Linux-B", &server, &|_| {}).is_err()
        );

        // 4. Device B enters correct passphrase -> auto-merges A's line 1 & B's offline line 4 via B's base_text!
        let b_report =
            run_webdav_sync_with_backend(&vault_b, &e2ee_cfg, "Linux-B", &server, &|_| {}).unwrap();
        assert_eq!(b_report.auto_merged, 1);
        assert!(b_report.conflicts.is_empty());
        assert_eq!(
            fs::read_to_string(vault_b.join("日记/2026-12-23.md")).unwrap(),
            "line 1 FROM-A\nline 2\nline 3\nline 4 FROM-B\n"
        );

        // 5. Device A creates a brand-new Chinese note -> Device B downloads & discovers exact path
        fs::write(vault_a.join("秘密计划.md"), "# 加密测试\n").unwrap();
        let a_sync2 =
            run_webdav_sync_with_backend(&vault_a, &e2ee_cfg, "MacBook-A", &server, &|_| {})
                .unwrap();
        assert_eq!(a_sync2.downloaded, 1); // received merged 2026-12-23.md
        assert_eq!(a_sync2.uploaded, 1); // uploaded 秘密计划.md
        assert_eq!(
            fs::read_to_string(vault_a.join("日记/2026-12-23.md")).unwrap(),
            "line 1 FROM-A\nline 2\nline 3\nline 4 FROM-B\n"
        );

        let b_sync2 =
            run_webdav_sync_with_backend(&vault_b, &e2ee_cfg, "Linux-B", &server, &|_| {}).unwrap();
        assert_eq!(b_sync2.downloaded, 1);
        assert_eq!(
            fs::read_to_string(vault_b.join("秘密计划.md")).unwrap(),
            "# 加密测试\n"
        );

        // 6. Explicit decrypt back to plaintext removes `.mid-e2ee/` and restores readable remote files
        let dec_report = decrypt_webdav_to_plaintext_with_backend(
            &vault_a,
            &e2ee_cfg,
            "MacBook-A",
            &server,
            &|_| {},
        )
        .unwrap();
        assert!(dec_report.uploaded >= 2);
        let post_keys = server.keys();
        assert!(!post_keys.iter().any(|k| k.starts_with(E2EE_DIR)));
        assert!(post_keys.iter().any(|k| k == "秘密计划.md"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn propfind_normalizes_quoted_weak_etags_and_falls_back_to_lastmod_len() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <d:multistatus xmlns:d="DAV:">
          <d:response>
            <d:href>/dav/a.md</d:href>
            <d:propstat><d:prop><d:getetag>W/&quot;abc-123&quot;</d:getetag></d:prop></d:propstat>
          </d:response>
          <d:response>
            <d:href>/dav/b.md</d:href>
            <d:propstat><d:prop><d:getlastmodified>Thu, 31 Dec 2026 09:00:00 GMT</d:getlastmodified><d:getcontentlength>42</d:getcontentlength></d:prop></d:propstat>
          </d:response>
        </d:multistatus>"#;
        let map = parse_propfind_xml("https://example.com/dav", xml);
        assert_eq!(map.get("a.md").map(|s| s.as_str()), Some("abc-123"));
        assert_eq!(
            map.get("b.md").map(|s| s.as_str()),
            Some("lm:Thu, 31 Dec 2026 09:00:00 GMT|len:42")
        );
    }

    #[test]
    fn webdav_sync_checkpoints_progress_and_resumes_incrementally_after_http_error() {
        struct FlakyGetBackend {
            inner: MemoryWebDavBackend,
            fail_on_get_n: std::sync::atomic::AtomicUsize,
            get_count: std::sync::atomic::AtomicUsize,
        }
        impl WebDavBackend for FlakyGetBackend {
            fn propfind(&self, sub_dir: &str, depth: &str) -> Result<BTreeMap<String, String>, String> {
                self.inner.propfind(sub_dir, depth)
            }
            fn get_bytes(&self, rel_path: &str) -> Result<Option<Vec<u8>>, String> {
                let n = self
                    .get_count
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                if rel_path != E2EE_MANIFEST_PATH
                    && self
                        .fail_on_get_n
                        .load(std::sync::atomic::Ordering::SeqCst)
                        == n
                {
                    return Err("Simulated tunnel EOF".to_string());
                }
                self.inner.get_bytes(rel_path)
            }
            fn put_bytes(&self, rel_path: &str, data: &[u8], ct: &str) -> Result<String, String> {
                self.inner.put_bytes(rel_path, data, ct)
            }
            fn mkcol(&self, dir_path: &str) -> Result<(), String> {
                self.inner.mkcol(dir_path)
            }
            fn delete(&self, rel_path: &str) -> Result<(), String> {
                self.inner.delete(rel_path)
            }
        }

        let root = std::env::temp_dir().join(format!("mid_resume_{}", uuid::Uuid::new_v4()));
        let vault_a = root.join("a");
        let vault_b = root.join("b");
        fs::create_dir_all(&vault_a).unwrap();
        fs::create_dir_all(&vault_b).unwrap();
        for name in ["1.md", "2.md", "3.md"] {
            fs::write(vault_a.join(name), format!("# {}\n", name)).unwrap();
        }
        let cfg = SyncConfig {
            mode: SyncMode::WebDav,
            webdav_url: "https://dav.example.com/vault".to_string(),
            webdav_e2ee: true,
            webdav_e2ee_passphrase: "resume-pass".to_string(),
            ..Default::default()
        };
        let backend = FlakyGetBackend {
            inner: MemoryWebDavBackend::new(),
            fail_on_get_n: std::sync::atomic::AtomicUsize::new(0),
            get_count: std::sync::atomic::AtomicUsize::new(0),
        };
        // Device A uploads 3 encrypted files
        run_webdav_sync_with_backend(&vault_a, &cfg, "Dev-A", &backend, &|_| {}).unwrap();

        // Device B starts downloading and hits a simulated tunnel EOF on the 3rd GET (1st is manifest, 2nd is file 1, 3rd is file 2)
        backend.get_count.store(0, std::sync::atomic::Ordering::SeqCst);
        backend
            .fail_on_get_n
            .store(3, std::sync::atomic::Ordering::SeqCst);
        assert!(run_webdav_sync_with_backend(&vault_b, &cfg, "Dev-B", &backend, &|_| {}).is_err());

        // Resume sync on Device B without errors: file 1 must already be checkpointed and NOT re-fetched!
        backend.get_count.store(0, std::sync::atomic::Ordering::SeqCst);
        backend
            .fail_on_get_n
            .store(0, std::sync::atomic::Ordering::SeqCst);
        let resumed =
            run_webdav_sync_with_backend(&vault_b, &cfg, "Dev-B", &backend, &|_| {}).unwrap();
        assert_eq!(resumed.downloaded, 2); // only remaining 2 files!
        // Total GETs = 1 (manifest) + 2 (remaining files) = 3 (not 4!)
        assert_eq!(
            backend.get_count.load(std::sync::atomic::Ordering::SeqCst),
            3
        );

        // Next sync must be 100% incremental (0 file GETs — only 1 manifest GET + 1 PROPFIND!)
        backend.get_count.store(0, std::sync::atomic::Ordering::SeqCst);
        let noop = run_webdav_sync_with_backend(&vault_b, &cfg, "Dev-B", &backend, &|_| {}).unwrap();
        assert_eq!(noop.downloaded, 0);
        assert_eq!(noop.uploaded, 0);
        assert_eq!(
            backend.get_count.load(std::sync::atomic::Ordering::SeqCst),
            1
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn webdav_sync_propagates_deletions_and_protects_concurrent_edits() {
        for e2ee in [false, true] {
            let root = std::env::temp_dir().join(format!(
                "mid_del_sync_{}_{}",
                e2ee,
                uuid::Uuid::new_v4()
            ));
            let vault_a = root.join("a");
            let vault_b = root.join("b");
            fs::create_dir_all(&vault_a).unwrap();
            fs::create_dir_all(&vault_b).unwrap();
            fs::write(vault_a.join("delete_me.md"), "# Bye\n").unwrap();
            fs::write(vault_a.join("edit_wins.md"), "# Original\n").unwrap();

            let cfg = SyncConfig {
                mode: SyncMode::WebDav,
                webdav_url: "https://dav.example.com/vault".to_string(),
                webdav_e2ee: e2ee,
                webdav_e2ee_passphrase: if e2ee {
                    "del-secret".to_string()
                } else {
                    String::new()
                },
                ..Default::default()
            };
            let server = MemoryWebDavBackend::new();

            // Initial sync: both A and B have both files
            run_webdav_sync_with_backend(&vault_a, &cfg, "Dev-A", &server, &|_| {}).unwrap();
            run_webdav_sync_with_backend(&vault_b, &cfg, "Dev-B", &server, &|_| {}).unwrap();
            assert!(vault_b.join("delete_me.md").exists());
            assert!(vault_b.join("edit_wins.md").exists());

            // 1. Device A deletes `delete_me.md` locally and syncs -> deleted on remote & never resurrected!
            fs::remove_file(vault_a.join("delete_me.md")).unwrap();
            let a_del =
                run_webdav_sync_with_backend(&vault_a, &cfg, "Dev-A", &server, &|_| {}).unwrap();
            assert_eq!(a_del.deleted, 1);
            assert_eq!(a_del.downloaded, 0);
            assert!(!vault_a.join("delete_me.md").exists());

            // Device B syncs -> receives deletion and removes local copy!
            let b_del =
                run_webdav_sync_with_backend(&vault_b, &cfg, "Dev-B", &server, &|_| {}).unwrap();
            assert_eq!(b_del.deleted, 1);
            assert!(!vault_b.join("delete_me.md").exists());
            assert!(b_del.changed_files.contains(&"delete_me.md".to_string()));

            // 2. Concurrent delete on A vs edit on B -> edit wins, zero data loss!
            fs::remove_file(vault_a.join("edit_wins.md")).unwrap();
            fs::write(vault_b.join("edit_wins.md"), "# Important Edit From B\n").unwrap();
            run_webdav_sync_with_backend(&vault_b, &cfg, "Dev-B", &server, &|_| {}).unwrap();
            let a_safe =
                run_webdav_sync_with_backend(&vault_a, &cfg, "Dev-A", &server, &|_| {}).unwrap();
            assert_eq!(a_safe.deleted, 0);
            assert_eq!(a_safe.downloaded, 1);
            assert_eq!(
                fs::read_to_string(vault_a.join("edit_wins.md")).unwrap(),
                "# Important Edit From B\n"
            );

            let _ = fs::remove_dir_all(&root);
        }
    }
}
