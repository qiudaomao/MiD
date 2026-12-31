use crate::parser::{ParsedFrontmatter, extract_all_tags, split_frontmatter};
#[cfg(feature = "gui")]
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileSortOrder {
    /// Latest modified first, tie-broken by latest creation date, then name A–Z.
    ModifiedDesc,
    /// Latest created first, tie-broken by latest modification date, then name A–Z.
    CreatedDesc,
    /// Alphabetical A–Z.
    NameAsc,
}

fn system_time_to_secs(t: Result<SystemTime, std::io::Error>) -> i64 {
    t.ok()
        .and_then(|st| st.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

const MAX_INDEX_FILE_BYTES: u64 = 2 * 1024 * 1024; // Skip >2 MB files during background indexing

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    Markdown,
    PlainText,
    Todo,
}

impl NoteKind {
    pub fn from_path(path: &Path) -> Option<Self> {
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            if crate::todo::is_todo_md_path(name) {
                return Some(Self::Todo);
            }
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "md" | "markdown" => Some(Self::Markdown),
            "txt" | "text" | "log" => Some(Self::PlainText),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::PlainText => "Plain Text",
            Self::Todo => "Todo",
        }
    }
}

#[derive(Clone, Debug)]
pub struct NoteEntry {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub file_name: String,
    pub title: String,
    pub kind: NoteKind,
    pub modified_secs: i64,
    pub created_secs: i64,
    pub tags: Vec<String>,
    pub frontmatter: Option<Arc<ParsedFrontmatter>>,
    pub content: Arc<str>,
    pub content_loaded: bool,
}

#[derive(Clone, Debug)]
pub struct NoteIndexUpdate {
    pub rel_path: String,
    pub title: String,
    pub tags: Vec<String>,
    pub frontmatter: Option<Arc<ParsedFrontmatter>>,
    pub content: Arc<str>,
}

#[derive(Clone, Debug)]
pub struct FolderNode {
    pub name: String,
    pub rel_path: String,
    pub total_files: usize,
    pub latest_modified: i64,
    pub latest_created: i64,
    pub folders: Vec<FolderNode>,
    pub files: Vec<String>, // rel_paths into Vault::notes
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ObsidianBookmarksFile {
    #[serde(default)]
    items: Vec<ObsidianBookmarkItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ObsidianBookmarkItem {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Vault {
    pub root: PathBuf,
    pub name: String,
    pub assets_folder: String,
    pub notes: Vec<NoteEntry>,
    note_index: HashMap<String, usize>,
    /// Explicit folder paths (ensuring empty folders also appear in the sidebar tree).
    pub folders: BTreeSet<String>,
    pub tree: FolderNode,
    pub tags: BTreeMap<String, Vec<String>>,
    pub bookmarks: BTreeSet<String>,
    pub pins: BTreeSet<String>,
}

impl Vault {
    /// Instant empty placeholder while a background scan runs.
    pub fn empty(root: PathBuf, assets_folder: String) -> Self {
        let name = root
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Vault")
            .to_string();
        Self {
            root,
            name: name.clone(),
            assets_folder,
            notes: Vec::new(),
            note_index: HashMap::new(),
            folders: BTreeSet::new(),
            tree: FolderNode {
                name,
                rel_path: String::new(),
                total_files: 0,
                latest_modified: 0,
                latest_created: 0,
                folders: Vec::new(),
                files: Vec::new(),
            },
            tags: BTreeMap::new(),
            bookmarks: BTreeSet::new(),
            pins: BTreeSet::new(),
        }
    }

    /// Synchronous full open (used by unit tests). UI uses `scan_structure` + background indexing.
    #[cfg(test)]
    pub fn open(root: PathBuf, assets_folder: String) -> Self {
        let mut vault = Self::scan_structure(root, assets_folder);
        let jobs = vault.indexing_jobs();
        let updates = index_notes_batch(&jobs);
        vault.apply_index_batch(updates);
        vault
    }

    /// Phase 1 (runs on background thread): fast metadata-only directory walk + bookmarks.
    /// Does NOT read `.md`/`.txt` file contents so even 10,000-note vaults scan rapidly.
    pub fn scan_structure(root: PathBuf, assets_folder: String) -> Self {
        let mut vault = Self::empty(root, assets_folder);
        let mut entries = Vec::new();

        for entry in WalkDir::new(&vault.root)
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
            if entry.file_type().is_dir() {
                if entry.depth() > 0 {
                    if let Ok(rel) = entry.path().strip_prefix(&vault.root) {
                        let rel_dir = normalize_rel_path(rel);
                        if !rel_dir.is_empty() && rel_dir != vault.assets_folder {
                            vault.folders.insert(rel_dir);
                        }
                    }
                }
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let Some(kind) = NoteKind::from_path(path) else {
                continue;
            };
            let Ok(rel) = path.strip_prefix(&vault.root) else {
                continue;
            };
            let rel_path = normalize_rel_path(rel);
            let file_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&rel_path)
                .to_string();
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name)
                .to_string();

            let meta = entry.metadata().ok();
            let modified_secs = meta
                .as_ref()
                .map(|m| system_time_to_secs(m.modified()))
                .unwrap_or(0);
            let created_secs = meta
                .as_ref()
                .map(|m| system_time_to_secs(m.created()))
                .unwrap_or(modified_secs);

            entries.push(NoteEntry {
                rel_path,
                abs_path: path.to_path_buf(),
                file_name,
                title,
                kind,
                modified_secs,
                created_secs,
                tags: Vec::new(),
                frontmatter: None,
                content: Arc::from(""),
                content_loaded: false,
            });
        }

        vault.notes = entries;
        vault.load_bookmarks();
        vault.load_pins();
        vault.resort(FileSortOrder::ModifiedDesc);
        vault
    }

    /// Re-sort vault notes and folder tree according to `order` (pinned files always appear first).
    pub fn resort(&mut self, order: FileSortOrder) {
        let pins = &self.pins;
        self.notes
            .sort_by(|a, b| compare_notes(a, b, order, pins));
        self.rebuild_note_index();
        self.tree = build_folder_tree(
            &self.name,
            &self.notes,
            &self.note_index,
            &self.folders,
            &self.pins,
            order,
        );
    }

    pub fn indexing_jobs(&self) -> Vec<(String, PathBuf, NoteKind)> {
        self.notes
            .iter()
            .map(|n| (n.rel_path.clone(), n.abs_path.clone(), n.kind))
            .collect()
    }

    /// Merge a chunk of background-indexed notes into the vault and incrementally update tag index (O(batch)).
    pub fn apply_index_batch(&mut self, updates: Vec<NoteIndexUpdate>) {
        for upd in updates {
            if let Some(&idx) = self.note_index.get(&upd.rel_path) {
                let note = &mut self.notes[idx];
                // Don't overwrite if user already edited/loaded this note on demand
                if !note.content_loaded {
                    let rel = note.rel_path.clone();
                    let new_tags = upd.tags;
                    note.title = upd.title;
                    note.tags = new_tags.clone();
                    note.frontmatter = upd.frontmatter;
                    note.content = upd.content;
                    note.content_loaded = true;
                    for tag in new_tags {
                        let list = self.tags.entry(tag).or_default();
                        if !list.iter().any(|p| p == &rel) {
                            list.push(rel.clone());
                        }
                    }
                }
            }
        }
    }

    /// Collect all folder relative paths in the tree (useful for auto-collapsing huge vaults).
    pub fn all_folder_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        collect_folder_paths(&self.tree, &mut out);
        out
    }

    fn rebuild_note_index(&mut self) {
        self.note_index.clear();
        self.note_index.reserve(self.notes.len());
        for (idx, note) in self.notes.iter().enumerate() {
            self.note_index.insert(note.rel_path.clone(), idx);
        }
    }

    /// O(1) note lookup by relative path.
    pub fn note(&self, rel_path: &str) -> Option<&NoteEntry> {
        let &idx = self.note_index.get(rel_path)?;
        self.notes.get(idx)
    }

    /// Resolve an Obsidian `[[wikilink]]` target (stem, filename, or relative path) to a note `rel_path`.
    pub fn resolve_note_link(&self, target: &str) -> Option<String> {
        let clean = target
            .split('#')
            .next()
            .unwrap_or(target)
            .trim()
            .replace('\\', "/");
        if clean.is_empty() {
            return None;
        }
        if self.note_index.contains_key(&clean) {
            return Some(clean);
        }
        let with_md = if clean.ends_with(".md") {
            clean.clone()
        } else {
            format!("{}.md", clean)
        };
        if self.note_index.contains_key(&with_md) {
            return Some(with_md);
        }
        // Match by file stem or filename (case-insensitive, Obsidian convention)
        let target_lower = clean.to_ascii_lowercase();
        let target_md_lower = with_md.to_ascii_lowercase();
        for note in &self.notes {
            let fname_lower = note.file_name.to_ascii_lowercase();
            let stem_lower = fname_lower
                .strip_suffix(".md")
                .or_else(|| fname_lower.strip_suffix(".markdown"))
                .or_else(|| fname_lower.strip_suffix(".txt"))
                .unwrap_or(&fname_lower);
            if fname_lower == target_lower
                || fname_lower == target_md_lower
                || stem_lower == target_lower
                || note.title.eq_ignore_ascii_case(&clean)
            {
                return Some(note.rel_path.clone());
            }
        }
        None
    }

    /// Incrementally update tag index when a single note's tags change.
    fn update_note_tags_incremental(&mut self, rel_path: &str, old_tags: &[String], new_tags: &[String]) {
        for old in old_tags {
            if !new_tags.iter().any(|t| t == old) {
                if let Some(list) = self.tags.get_mut(old) {
                    list.retain(|p| p != rel_path);
                    if list.is_empty() {
                        self.tags.remove(old);
                    }
                }
            }
        }
        for tag in new_tags {
            if !old_tags.iter().any(|t| t == tag) {
                let list = self.tags.entry(tag.clone()).or_default();
                if !list.iter().any(|p| p == rel_path) {
                    list.push(rel_path.to_string());
                }
            }
        }
    }

    /// Load a single note's contents on demand from disk if background indexing hasn't reached it yet.
    pub fn ensure_note_loaded(&mut self, rel_path: &str) -> Option<String> {
        let &idx = self.note_index.get(rel_path)?;
        if self.notes[idx].content_loaded {
            return Some(self.notes[idx].content.to_string());
        }

        let abs = self.notes[idx].abs_path.clone();
        let kind = self.notes[idx].kind;
        let content = fs::read_to_string(&abs).unwrap_or_default();
        let (fm, _) = if kind != NoteKind::PlainText {
            split_frontmatter(&content)
        } else {
            (None, content.as_str())
        };
        let tags = extract_all_tags(&content);
        let title = fm
            .as_ref()
            .and_then(|f| f.title.clone())
            .unwrap_or_else(|| {
                abs.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&self.notes[idx].file_name)
                    .to_string()
            });

        let old_tags = std::mem::replace(&mut self.notes[idx].tags, tags.clone());
        let note = &mut self.notes[idx];
        note.title = title;
        note.frontmatter = fm.map(Arc::new);
        note.content = Arc::from(content.as_str());
        note.content_loaded = true;
        self.update_note_tags_incremental(rel_path, &old_tags, &tags);
        Some(content)
    }

    pub fn update_note_content(&mut self, rel_path: &str, new_content: String) -> Result<(), String> {
        let &idx = self
            .note_index
            .get(rel_path)
            .ok_or_else(|| format!("Note not found: {}", rel_path))?;
        let abs_path = self.notes[idx].abs_path.clone();

        fs::write(&abs_path, &new_content).map_err(|e| format!("Failed to save: {}", e))?;

        let (fm, _) = if self.notes[idx].kind != NoteKind::PlainText {
            split_frontmatter(&new_content)
        } else {
            (None, new_content.as_str())
        };
        let new_tags = extract_all_tags(&new_content);
        let title = fm
            .as_ref()
            .and_then(|f| f.title.clone())
            .unwrap_or_else(|| {
                abs_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&self.notes[idx].file_name)
                    .to_string()
            });

        let old_tags = std::mem::replace(&mut self.notes[idx].tags, new_tags.clone());
        let now_secs = system_time_to_secs(Ok(SystemTime::now()));
        let note = &mut self.notes[idx];
        note.title = title;
        note.modified_secs = now_secs;
        note.frontmatter = fm.map(Arc::new);
        note.content = Arc::from(new_content.as_str());
        note.content_loaded = true;

        self.update_note_tags_incremental(rel_path, &old_tags, &new_tags);
        Ok(())
    }

    /// Register an existing file on disk (e.g. newly created `MiD.todo.md`) into the vault index.
    pub fn ensure_file_registered(&mut self, abs_path: &Path, order: FileSortOrder) -> Option<String> {
        let rel = abs_path.strip_prefix(&self.root).ok()?;
        let rel_path = normalize_rel_path(rel);
        if self.note_index.contains_key(&rel_path) {
            return Some(rel_path);
        }
        let content = fs::read_to_string(abs_path).unwrap_or_default();
        self.create_note_with_order(&rel_path, &content, order).ok()
    }

    /// Return all `*.todo.md` relative paths in the vault.
    pub fn todo_files(&self) -> Vec<String> {
        self.notes
            .iter()
            .filter(|n| n.kind == NoteKind::Todo)
            .map(|n| n.rel_path.clone())
            .collect()
    }

    /// Create a unique `Untitled.todo.md` inside `folder_rel` (or vault root if `None`).
    pub fn create_todo_in_folder(
        &mut self,
        folder_rel: Option<&str>,
        order: FileSortOrder,
    ) -> Result<String, String> {
        self.create_todo_in_folder_with_tags(folder_rel, &[], order)
    }

    /// Create a unique `Untitled.todo.md` inside `folder_rel` with built-in timestamps & tags.
    pub fn create_todo_in_folder_with_tags(
        &mut self,
        folder_rel: Option<&str>,
        extra_tags: &[String],
        order: FileSortOrder,
    ) -> Result<String, String> {
        let prefix = folder_rel
            .map(|f| f.trim_matches('/'))
            .filter(|f| !f.is_empty());
        let mut candidate = match prefix {
            Some(dir) => format!("{}/Untitled.todo.md", dir),
            None => "Untitled.todo.md".to_string(),
        };
        let mut n = 2usize;
        while self.note_index.contains_key(&candidate) || self.root.join(&candidate).exists() {
            candidate = match prefix {
                Some(dir) => format!("{}/Untitled {}.todo.md", dir, n),
                None => format!("Untitled {}.todo.md", n),
            };
            n += 1;
        }
        let fname = candidate.rsplit('/').next().unwrap_or(&candidate);
        let stem = note_stem_from_filename(fname);
        let mut tags = vec!["todo".to_string()];
        for tag in extra_tags {
            let clean = tag.trim().trim_start_matches('#');
            if !clean.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(clean)) {
                tags.push(clean.to_string());
            }
        }
        let initial = build_new_note_content(&stem, &tags);
        self.create_note_with_order(&candidate, &initial, order)
    }

    /// Create a unique `Untitled.md` inside `folder_rel` (or vault root if `None`) with built-in properties.
    pub fn create_note_in_folder(
        &mut self,
        folder_rel: Option<&str>,
        order: FileSortOrder,
    ) -> Result<String, String> {
        self.create_note_in_folder_with_tags(folder_rel, &[], order)
    }

    /// Create a unique `Untitled.md` inside `folder_rel` with built-in `title`, `created`, `updated`, and optional `tags`.
    pub fn create_note_in_folder_with_tags(
        &mut self,
        folder_rel: Option<&str>,
        tags: &[String],
        order: FileSortOrder,
    ) -> Result<String, String> {
        let prefix = folder_rel
            .map(|f| f.trim_matches('/'))
            .filter(|f| !f.is_empty());
        let mut candidate = match prefix {
            Some(dir) => format!("{}/Untitled.md", dir),
            None => "Untitled.md".to_string(),
        };
        let mut n = 2usize;
        while self.note_index.contains_key(&candidate) || self.root.join(&candidate).exists() {
            candidate = match prefix {
                Some(dir) => format!("{}/Untitled {}.md", dir, n),
                None => format!("Untitled {}.md", n),
            };
            n += 1;
        }
        let fname = candidate.rsplit('/').next().unwrap_or(&candidate);
        let stem = note_stem_from_filename(fname);
        let initial = build_new_note_content(&stem, tags);
        self.create_note_with_order(&candidate, &initial, order)
    }

    /// Create a unique plain-text `Untitled.txt` inside `folder_rel` (or vault root if `None`).
    pub fn create_txt_in_folder(
        &mut self,
        folder_rel: Option<&str>,
        order: FileSortOrder,
    ) -> Result<String, String> {
        let prefix = folder_rel
            .map(|f| f.trim_matches('/'))
            .filter(|f| !f.is_empty());
        let mut candidate = match prefix {
            Some(dir) => format!("{}/Untitled.txt", dir),
            None => "Untitled.txt".to_string(),
        };
        let mut n = 2usize;
        while self.note_index.contains_key(&candidate) || self.root.join(&candidate).exists() {
            candidate = match prefix {
                Some(dir) => format!("{}/Untitled {}.txt", dir, n),
                None => format!("Untitled {}.txt", n),
            };
            n += 1;
        }
        self.create_note_with_order(&candidate, "", order)
    }

    /// Create a unique `Untitled.md` (or `Untitled 2.md`, ...) immediately in the vault root.
    #[cfg(test)]
    pub fn create_untitled_note(&mut self, order: FileSortOrder) -> Result<String, String> {
        self.create_note_in_folder(None, order)
    }

    /// Create a unique `New Folder` inside `parent_rel` (or vault root if `None`).
    pub fn create_folder(
        &mut self,
        parent_rel: Option<&str>,
        order: FileSortOrder,
    ) -> Result<String, String> {
        let prefix = parent_rel
            .map(|f| f.trim_matches('/'))
            .filter(|f| !f.is_empty());
        let mut candidate = match prefix {
            Some(dir) => format!("{}/New Folder", dir),
            None => "New Folder".to_string(),
        };
        let mut n = 2usize;
        while self.folders.contains(&candidate) || self.root.join(&candidate).exists() {
            candidate = match prefix {
                Some(dir) => format!("{}/New Folder {}", dir, n),
                None => format!("New Folder {}", n),
            };
            n += 1;
        }
        let abs = self.root.join(&candidate);
        fs::create_dir_all(&abs).map_err(|e| format!("Failed to create folder: {}", e))?;
        self.folders.insert(candidate.clone());
        self.resort(order);
        Ok(candidate)
    }

    /// Rename a folder on disk and update all contained notes, subfolders, tags, and bookmarks.
    pub fn rename_folder(
        &mut self,
        old_rel: &str,
        new_name_input: &str,
        order: FileSortOrder,
    ) -> Result<String, String> {
        let trimmed = new_name_input.trim().replace('\\', "/").trim_matches('/').to_string();
        if trimmed.is_empty() {
            return Err("Folder name cannot be empty".to_string());
        }
        let old_clean = old_rel.trim_matches('/');
        let new_rel = if trimmed.contains('/') {
            trimmed
        } else if let Some((parent, _)) = old_clean.rsplit_once('/') {
            format!("{}/{}", parent, trimmed)
        } else {
            trimmed
        };
        if new_rel == old_clean {
            return Ok(new_rel);
        }
        let old_abs = self.root.join(old_clean);
        let new_abs = self.root.join(&new_rel);
        if new_abs.exists() {
            return Err(format!("Folder '{}' already exists", new_rel));
        }
        if let Some(parent) = new_abs.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::rename(&old_abs, &new_abs).map_err(|e| format!("Failed to rename folder: {}", e))?;

        let old_prefix = format!("{}/", old_clean);
        let new_prefix = format!("{}/", new_rel);

        // Update all notes inside this folder
        for note in &mut self.notes {
            if let Some(rest) = note.rel_path.strip_prefix(&old_prefix) {
                let updated = format!("{}{}", new_prefix, rest);
                note.abs_path = self.root.join(&updated);
                note.rel_path = updated;
            }
        }
        // Update tags map
        for list in self.tags.values_mut() {
            for p in list.iter_mut() {
                if let Some(rest) = p.strip_prefix(&old_prefix) {
                    *p = format!("{}{}", new_prefix, rest);
                }
            }
        }
        // Update bookmarks
        let mut bm_changed = false;
        let updated_bms: BTreeSet<String> = self
            .bookmarks
            .iter()
            .map(|p| {
                if let Some(rest) = p.strip_prefix(&old_prefix) {
                    bm_changed = true;
                    format!("{}{}", new_prefix, rest)
                } else {
                    p.clone()
                }
            })
            .collect();
        if bm_changed {
            self.bookmarks = updated_bms;
            self.save_bookmarks();
        }
        // Update pins
        let mut pin_changed = false;
        let updated_pins: BTreeSet<String> = self
            .pins
            .iter()
            .map(|p| {
                if let Some(rest) = p.strip_prefix(&old_prefix) {
                    pin_changed = true;
                    format!("{}{}", new_prefix, rest)
                } else {
                    p.clone()
                }
            })
            .collect();
        if pin_changed {
            self.pins = updated_pins;
            self.save_pins();
        }
        // Update explicit folder registry
        let updated_folders: BTreeSet<String> = self
            .folders
            .iter()
            .map(|f| {
                if f == old_clean {
                    new_rel.clone()
                } else if let Some(rest) = f.strip_prefix(&old_prefix) {
                    format!("{}{}", new_prefix, rest)
                } else {
                    f.clone()
                }
            })
            .collect();
        self.folders = updated_folders;
        self.folders.insert(new_rel.clone());

        self.resort(order);
        Ok(new_rel)
    }

    /// Delete a folder (moving to macOS Trash when available) and remove all notes inside it.
    /// Returns the list of deleted note relative paths.
    pub fn delete_folder(
        &mut self,
        folder_rel: &str,
        order: FileSortOrder,
    ) -> Result<Vec<String>, String> {
        let clean = folder_rel.trim_matches('/');
        let abs = self.root.join(clean);
        if abs.exists() {
            #[cfg(feature = "gui")]
            crate::macos_menu::trash_or_remove_file(&abs)?;
            #[cfg(not(feature = "gui"))]
            fs::remove_dir_all(&abs).map_err(|e| format!("Failed to delete folder: {}", e))?;
        }

        let prefix = format!("{}/", clean);
        let mut removed_notes = Vec::new();
        let mut removed_pairs: Vec<(String, Vec<String>)> = Vec::new();
        self.notes.retain(|n| {
            if n.rel_path.starts_with(&prefix) {
                removed_notes.push(n.rel_path.clone());
                removed_pairs.push((n.rel_path.clone(), n.tags.clone()));
                false
            } else {
                true
            }
        });

        for (rel, tags) in removed_pairs {
            self.update_note_tags_incremental(&rel, &tags, &[]);
        }

        let prev_bm_len = self.bookmarks.len();
        self.bookmarks.retain(|p| !p.starts_with(&prefix));
        if self.bookmarks.len() != prev_bm_len {
            self.save_bookmarks();
        }

        let prev_pin_len = self.pins.len();
        self.pins.retain(|p| !p.starts_with(&prefix));
        if self.pins.len() != prev_pin_len {
            self.save_pins();
        }

        self.folders.retain(|f| f != clean && !f.starts_with(&prefix));
        self.resort(order);
        Ok(removed_notes)
    }

    #[allow(dead_code)]
    pub fn create_note(&mut self, rel_path: &str, initial_content: &str) -> Result<String, String> {
        self.create_note_with_order(rel_path, initial_content, FileSortOrder::ModifiedDesc)
    }

    pub fn create_note_with_order(
        &mut self,
        rel_path: &str,
        initial_content: &str,
        order: FileSortOrder,
    ) -> Result<String, String> {
        let clean_rel = rel_path.trim().trim_start_matches('/').replace('\\', "/");
        if clean_rel.is_empty() {
            return Err("Empty filename".to_string());
        }
        let abs = self.root.join(&clean_rel);
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if !abs.exists() {
            fs::write(&abs, initial_content).map_err(|e| e.to_string())?;
        }

        if !self.note_index.contains_key(&clean_rel) {
            let kind = NoteKind::from_path(&abs).unwrap_or(NoteKind::Markdown);
            let file_name = abs
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&clean_rel)
                .to_string();
            let (fm, _) = if kind != NoteKind::PlainText {
                split_frontmatter(initial_content)
            } else {
                (None, initial_content)
            };
            let tags = extract_all_tags(initial_content);
            let title = fm
                .as_ref()
                .and_then(|f| f.title.clone())
                .unwrap_or_else(|| {
                    abs.file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&file_name)
                        .to_string()
                });
            let now_secs = system_time_to_secs(Ok(SystemTime::now()));
            self.notes.push(NoteEntry {
                rel_path: clean_rel.clone(),
                abs_path: abs,
                file_name,
                title,
                kind,
                modified_secs: now_secs,
                created_secs: now_secs,
                tags: tags.clone(),
                frontmatter: fm.map(Arc::new),
                content: Arc::from(initial_content),
                content_loaded: true,
            });
            self.resort(order);
            self.update_note_tags_incremental(&clean_rel, &[], &tags);
        }

        Ok(clean_rel)
    }

    /// Move a note into `dest_folder` (`Some("Folder/Sub")` or `None` for vault root),
    /// preserving its filename, tags, pins, bookmarks, and content.
    pub fn move_note_to_folder(
        &mut self,
        old_rel: &str,
        dest_folder: Option<&str>,
        order: FileSortOrder,
    ) -> Result<(String, NoteKind), String> {
        let file_name = old_rel.rsplit('/').next().unwrap_or(old_rel);
        let target_rel = match dest_folder
            .map(|d| d.trim().replace('\\', "/"))
            .map(|d| d.trim_matches('/').to_string())
            .filter(|d| !d.is_empty())
        {
            Some(dir) => format!("{}/{}", dir, file_name),
            None => file_name.to_string(),
        };
        self.rename_note_to_exact_rel(old_rel, target_rel, order)
    }

    /// Rename a note in-place (preserving its parent folder unless a path is given),
    /// allowing the user to freely change both filename and extension (e.g. `.md` <-> `.txt`).
    pub fn rename_note(
        &mut self,
        old_rel: &str,
        new_name_input: &str,
        order: FileSortOrder,
    ) -> Result<(String, NoteKind), String> {
        let trimmed = new_name_input.trim().replace('\\', "/");
        if trimmed.is_empty() {
            return Err("Filename cannot be empty".to_string());
        }
        let new_rel = if trimmed.contains('/') {
            trimmed.trim_start_matches('/').to_string()
        } else if let Some((parent, _)) = old_rel.rsplit_once('/') {
            format!("{}/{}", parent, trimmed)
        } else {
            trimmed
        };
        self.rename_note_to_exact_rel(old_rel, new_rel, order)
    }

    fn rename_note_to_exact_rel(
        &mut self,
        old_rel: &str,
        new_rel: String,
        order: FileSortOrder,
    ) -> Result<(String, NoteKind), String> {
        let &idx = self
            .note_index
            .get(old_rel)
            .ok_or_else(|| format!("Note not found: {}", old_rel))?;

        if new_rel == old_rel {
            return Ok((new_rel, self.notes[idx].kind));
        }
        if self.note_index.contains_key(&new_rel) {
            return Err(format!("A note named '{}' already exists", new_rel));
        }

        let old_abs = self.notes[idx].abs_path.clone();
        let old_stem = note_stem_from_filename(&self.notes[idx].file_name);
        let new_abs = self.root.join(&new_rel);
        if let Some(parent) = new_abs.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        fs::rename(&old_abs, &new_abs).map_err(|e| format!("Failed to rename: {}", e))?;

        let new_kind = NoteKind::from_path(&new_abs).unwrap_or(NoteKind::PlainText);
        let new_file_name = new_abs
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&new_rel)
            .to_string();
        let new_stem = note_stem_from_filename(&new_file_name);

        // When renaming a Markdown / Todo note whose frontmatter `title:` or opening `# Heading`
        // still matches the old filename stem (e.g. `Untitled` -> `Meeting Notes`), update them!
        let mut synced_content: Option<String> = None;
        if new_kind != NoteKind::PlainText && !new_stem.is_empty() && old_stem != new_stem {
            if let Ok(disk_text) = fs::read_to_string(&new_abs) {
                let now_ts = format_now_timestamp();
                if let Some(updated) =
                    sync_note_content_on_rename(&disk_text, &old_stem, &new_stem, &now_ts)
                {
                    if fs::write(&new_abs, &updated).is_ok() {
                        synced_content = Some(updated);
                    }
                }
            }
        }

        let old_tags = self.notes[idx].tags.clone();
        let now_secs = system_time_to_secs(Ok(SystemTime::now()));
        {
            let note = &mut self.notes[idx];
            note.rel_path = new_rel.clone();
            note.abs_path = new_abs;
            note.file_name = new_file_name;
            note.kind = new_kind;
            note.modified_secs = now_secs;
            if let Some(updated) = synced_content {
                let (fm, _) = split_frontmatter(&updated);
                note.title = fm
                    .as_ref()
                    .and_then(|f| f.title.clone())
                    .unwrap_or_else(|| new_stem.clone());
                note.frontmatter = fm.map(Arc::new);
                note.content = Arc::from(updated.as_str());
                note.content_loaded = true;
            } else if note.frontmatter.as_ref().and_then(|f| f.title.as_ref()).is_none() {
                note.title = new_stem;
            }
        }

        // Update tag index entries from old_rel -> new_rel
        for tag in &old_tags {
            if let Some(list) = self.tags.get_mut(tag) {
                for p in list.iter_mut() {
                    if p == old_rel {
                        *p = new_rel.clone();
                    }
                }
            }
        }

        // Update bookmarks if bookmarked
        if self.bookmarks.remove(old_rel) {
            self.bookmarks.insert(new_rel.clone());
            self.save_bookmarks();
        }

        // Update pins if pinned
        if self.pins.remove(old_rel) {
            self.pins.insert(new_rel.clone());
            self.save_pins();
        }

        self.resort(order);
        Ok((new_rel, new_kind))
    }

    /// Delete a note from the vault (moving to macOS Trash when available, else removing from disk),
    /// and clean up its index, tags, bookmarks, and folder tree.
    pub fn delete_note(&mut self, rel_path: &str, order: FileSortOrder) -> Result<(), String> {
        let &idx = self
            .note_index
            .get(rel_path)
            .ok_or_else(|| format!("Note not found: {}", rel_path))?;
        let abs_path = self.notes[idx].abs_path.clone();
        let old_tags = self.notes[idx].tags.clone();

        if abs_path.exists() {
            #[cfg(feature = "gui")]
            crate::macos_menu::trash_or_remove_file(&abs_path)?;
            #[cfg(not(feature = "gui"))]
            fs::remove_file(&abs_path).map_err(|e| format!("Failed to delete file: {}", e))?;
        }

        self.notes.remove(idx);
        self.update_note_tags_incremental(rel_path, &old_tags, &[]);

        if self.bookmarks.remove(rel_path) {
            self.save_bookmarks();
        }

        if self.pins.remove(rel_path) {
            self.save_pins();
        }

        self.resort(order);
        Ok(())
    }

    fn bookmarks_path(&self) -> PathBuf {
        let obsidian = self.root.join(".obsidian").join("bookmarks.json");
        if obsidian.exists() || self.root.join(".obsidian").exists() {
            obsidian
        } else {
            crate::config::ensure_mid_dir(&self.root).join("bookmarks.json")
        }
    }

    fn load_bookmarks(&mut self) {
        self.bookmarks.clear();
        let candidates = [
            self.root.join(".obsidian").join("bookmarks.json"),
            self.root.join(".mid").join("bookmarks.json"),
            self.root.join(".mid-bookmarks.json"),
        ];
        for path in candidates {
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(parsed) = serde_json::from_str::<ObsidianBookmarksFile>(&raw) {
                    for item in parsed.items {
                        if item.kind == "file" && !item.path.is_empty() {
                            self.bookmarks.insert(item.path.replace('\\', "/"));
                        }
                    }
                    break;
                }
            }
        }
    }

    pub fn toggle_bookmark(&mut self, rel_path: &str) -> bool {
        let added = if self.bookmarks.contains(rel_path) {
            self.bookmarks.remove(rel_path);
            false
        } else {
            self.bookmarks.insert(rel_path.to_string());
            true
        };
        self.save_bookmarks();
        added
    }

    fn save_bookmarks(&self) {
        let path = self.bookmarks_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let file = ObsidianBookmarksFile {
            items: self
                .bookmarks
                .iter()
                .map(|p| ObsidianBookmarkItem {
                    kind: "file".to_string(),
                    path: p.clone(),
                    title: None,
                })
                .collect(),
        };
        if let Ok(json) = serde_json::to_string_pretty(&file) {
            let _ = fs::write(path, json);
        }
    }

    fn pins_path(&self) -> PathBuf {
        crate::config::ensure_mid_dir(&self.root).join("pins.json")
    }

    fn load_pins(&mut self) {
        self.pins.clear();
        let new_path = self.root.join(".mid").join("pins.json");
        let legacy_path = self.root.join(".mid-pins.json");
        let path = if new_path.exists() {
            new_path
        } else {
            legacy_path
        };
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(list) = serde_json::from_str::<Vec<String>>(&raw) {
                for p in list {
                    if !p.is_empty() {
                        self.pins.insert(p.replace('\\', "/"));
                    }
                }
            }
        }
    }

    pub fn toggle_pin(&mut self, rel_path: &str, _order: FileSortOrder) -> bool {
        let pinned = if self.pins.contains(rel_path) {
            self.pins.remove(rel_path);
            false
        } else {
            self.pins.insert(rel_path.to_string());
            true
        };
        self.save_pins();
        pinned
    }

    fn save_pins(&self) {
        let path = self.pins_path();
        let list: Vec<&String> = self.pins.iter().collect();
        if let Ok(json) = serde_json::to_string_pretty(&list) {
            let _ = fs::write(path, json);
        }
    }

    pub fn assets_dir_abs(&self) -> PathBuf {
        let p = PathBuf::from(&self.assets_folder);
        if p.is_absolute() {
            p
        } else {
            self.root.join(p)
        }
    }

    pub fn set_assets_folder_from_path(&mut self, picked: PathBuf) -> String {
        if let Ok(rel) = picked.strip_prefix(&self.root) {
            let s = normalize_rel_path(rel);
            self.assets_folder = if s.is_empty() {
                ".".to_string()
            } else {
                s
            };
        } else {
            self.assets_folder = picked.to_string_lossy().to_string();
        }
        self.assets_folder.clone()
    }

    /// Resolve a markdown image path (e.g. `assets/foo.png` or `foo.png`) to an existing local file.
    pub fn resolve_image_path(&self, current_note_rel: Option<&str>, img_ref: &str) -> Option<PathBuf> {
        let cleaned = img_ref.trim().trim_matches('"').trim_matches('\'');
        if cleaned.starts_with("http://") || cleaned.starts_with("https://") {
            return None;
        }
        let p = PathBuf::from(cleaned);
        if p.is_absolute() && p.exists() {
            return Some(p);
        }
        if let Some(note_rel) = current_note_rel {
            if let Some(parent) = Path::new(note_rel).parent() {
                let rel_to_note = self.root.join(parent).join(cleaned);
                if rel_to_note.exists() {
                    return Some(rel_to_note);
                }
            }
        }
        let from_root = self.root.join(cleaned);
        if from_root.exists() {
            return Some(from_root);
        }
        let from_assets = self.assets_dir_abs().join(cleaned);
        if from_assets.exists() {
            return Some(from_assets);
        }
        None
    }

    /// Read image from OS clipboard (macOS / Windows) and save as PNG into the configured assets folder.
    /// Returns `(markdown_link_path, abs_saved_path)`.
    #[cfg(feature = "gui")]
    pub fn save_clipboard_image(&self, note_stem: &str) -> Result<(String, PathBuf), String> {
        let mut clipboard = arboard::Clipboard::new()
            .map_err(|e| format!("Clipboard unavailable: {}", e))?;
        let img_data = clipboard
            .get_image()
            .map_err(|_| "No image in clipboard".to_string())?;

        let rgba = image::RgbaImage::from_raw(
            img_data.width as u32,
            img_data.height as u32,
            img_data.bytes.into_owned(),
        )
        .ok_or_else(|| "Invalid clipboard image dimensions".to_string())?;

        let assets_dir = self.assets_dir_abs();
        fs::create_dir_all(&assets_dir)
            .map_err(|e| format!("Cannot create assets folder: {}", e))?;

        let slug: String = note_stem
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let slug = slug.trim_matches('-');
        let prefix = if slug.is_empty() { "paste" } else { slug };
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        let filename = format!("{}-{}.png", prefix, stamp);
        let abs_path = assets_dir.join(&filename);

        rgba.save_with_format(&abs_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed saving PNG: {}", e))?;

        let link = if let Ok(rel) = abs_path.strip_prefix(&self.root) {
            normalize_rel_path(rel)
        } else {
            abs_path.to_string_lossy().to_string()
        };

        Ok((link, abs_path))
    }

    /// Create or open a clean starter vault in user's data dir when no vault has been opened yet.
    pub fn default_starter_vault() -> PathBuf {
        let base = dirs::document_dir()
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let vault_dir = base.join("MiD-Vault");
        if !vault_dir.exists() {
            let _ = fs::create_dir_all(vault_dir.join("Projects").join("MiD"));
            let _ = fs::create_dir_all(vault_dir.join("Daily"));
            let _ = fs::create_dir_all(vault_dir.join("assets"));

            let welcome = "---\ntitle: Welcome to MiD\nstatus: active\nauthor: MiD\ntags:\n  - gpui\n  - markdown\n  - welcome\ncreated: 2026-12-22\n---\n\n# Welcome to MiD\n\n**MiD** is a fast, native GPU-accelerated Markdown, Plain-Text, and Todo-Timeline app built with **GPUI** and compatible with **Obsidian** vaults.\n\n## Quick Shortcuts\n\n- `Cmd+Shift+P` (macOS) / `Ctrl+Shift+P` (Windows): **Goto Anywhere** (files, actions, tags, todos)\n- `Cmd+Shift+F` / `Ctrl+Shift+F`: **Quick Global Search** across `.md`, `.txt`, and YAML\n- `Cmd+E` / `Ctrl+E`: Cycle **Edit / Dual / View** modes\n- `Cmd+O` / `Ctrl+O`: **Open an Obsidian Vault** folder\n- `Cmd+S` / `Ctrl+S`: Save active note\n- `Cmd+V` / `Ctrl+V`: Paste text — or **auto-save clipboard screenshots** straight into your chosen assets folder!\n\n## Checklist\n\n- [x] Native GPUI rendering on macOS & Windows\n- [x] YAML frontmatter metadata parser\n- [x] Vim modal editor (`i`, `Esc`, `h/j/k/l`, `w/b`, `dd`, `yy`, `p`, `u`, `:w`)\n- [ ] Open your own Obsidian vault with `Open Vault`\n\n> Tip: Switch to the **Todos & Timeline** tab in the left rail to color-code tasks (`Emergency`, `Important`, `Hard`, `Easy`) and set start times like *3 days ago to now*.\n\n#productivity #notes\n";
            let _ = fs::write(vault_dir.join("Welcome.md"), welcome);

            let arch = "---\ntitle: MiD Architecture\nstatus: in-progress\ntags:\n  - gpui\n  - rust\n  - design\n---\n\n# MiD Architecture\n\n## Core Modules\n\n1. **Vault Engine** — Reads Obsidian folders, `.obsidian/bookmarks.json`, `.md`, and `.txt`.\n2. **YAML & Markdown Parser** — Extracts structured metadata cards and renders live preview.\n3. **Vim Buffer** — Supports `NORMAL`, `INSERT`, `VISUAL`, and `:command` modes.\n4. **Todo & Timeline** — Tracks urgency, difficulty, color tags, and duration bars.\n\n```rust\n// Fast native GPU rendering with GPUI\nfn main() {\n    println!(\"Hello from MiD!\");\n}\n```\n";
            let _ = fs::write(
                vault_dir.join("Projects").join("MiD").join("architecture.md"),
                arch,
            );

            let scratch = "Plain-text scratchpad (.txt)\n=============================\n\nMiD natively edits and searches plain-text notes right alongside Markdown.\n\nIdeas:\n- Pick an assets folder from the top bar so pasted images land cleanly inside it.\n- Use #tags even inside .txt files to group them in the sidebar.\n\n#scratch #ideas\n";
            let _ = fs::write(
                vault_dir.join("Projects").join("MiD").join("scratch.txt"),
                scratch,
            );

            let daily = "---\ntitle: 2026-12-22 Daily Log\ntags:\n  - daily\n---\n\n# Daily Log — 2026-12-22\n\n- [ ] Review roadmap tasks in Timeline view\n- [ ] Test image paste into `assets/`\n- [x] Launch MiD on macOS and Windows\n";
            let _ = fs::write(vault_dir.join("Daily").join("2026-12-22.md"), daily);
        }
        vault_dir
    }
}

/// Phase 2 worker (runs on background executor): read & parse a chunk of notes without blocking UI.
pub fn index_notes_batch(jobs: &[(String, PathBuf, NoteKind)]) -> Vec<NoteIndexUpdate> {
    let mut updates = Vec::with_capacity(jobs.len());
    for (rel_path, abs_path, kind) in jobs {
        // Skip unexpectedly large files (>2 MB) to keep indexing instantaneous
        let size_ok = fs::metadata(abs_path)
            .map(|m| m.len() <= MAX_INDEX_FILE_BYTES)
            .unwrap_or(false);
        if !size_ok {
            continue;
        }
        let Ok(content) = fs::read_to_string(abs_path) else {
            continue;
        };
        let (frontmatter, _) = if *kind != NoteKind::PlainText {
            split_frontmatter(&content)
        } else {
            (None, content.as_str())
        };
        let tags = extract_all_tags(&content);
        let title = frontmatter
            .as_ref()
            .and_then(|fm| fm.title.clone())
            .unwrap_or_else(|| {
                abs_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(rel_path)
                    .to_string()
            });

        updates.push(NoteIndexUpdate {
            rel_path: rel_path.clone(),
            title,
            tags,
            frontmatter: frontmatter.map(Arc::new),
            content: Arc::from(content.as_str()),
        });
    }
    updates
}

pub fn cmp_ignore_ascii_case(a: &str, b: &str) -> std::cmp::Ordering {
    for (ca, cb) in a.bytes().zip(b.bytes()) {
        let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

pub fn normalize_rel_path(path: &Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn collect_folder_paths(node: &FolderNode, out: &mut Vec<String>) {
    for f in &node.folders {
        out.push(f.rel_path.clone());
        collect_folder_paths(f, out);
    }
}

/// Simple glob / wildcard matching (`*` matches 0+ chars, `?` matches 1 char), case-insensitive.
pub fn matches_wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.trim().to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    if p.is_empty() {
        return false;
    }
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Returns `true` if a file or folder should be hidden by any user-configured wildcard rule.
/// Checks both the full `rel_path`, every path segment, and `name`.
pub fn is_hidden_by_patterns(rel_path: &str, name: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    for pat in patterns {
        let pat = pat.trim();
        if pat.is_empty() {
            continue;
        }
        if matches_wildcard(pat, name) || matches_wildcard(pat, rel_path) {
            return true;
        }
        if !pat.contains('/') {
            for seg in rel_path.split('/') {
                if !seg.is_empty() && matches_wildcard(pat, seg) {
                    return true;
                }
            }
        }
    }
    false
}

fn compare_notes(
    a: &NoteEntry,
    b: &NoteEntry,
    order: FileSortOrder,
    _pins: &BTreeSet<String>,
) -> std::cmp::Ordering {
    match order {
        FileSortOrder::ModifiedDesc => b
            .modified_secs
            .cmp(&a.modified_secs)
            .then_with(|| b.created_secs.cmp(&a.created_secs))
            .then_with(|| cmp_ignore_ascii_case(&a.file_name, &b.file_name)),
        FileSortOrder::CreatedDesc => b
            .created_secs
            .cmp(&a.created_secs)
            .then_with(|| b.modified_secs.cmp(&a.modified_secs))
            .then_with(|| cmp_ignore_ascii_case(&a.file_name, &b.file_name)),
        FileSortOrder::NameAsc => cmp_ignore_ascii_case(&a.file_name, &b.file_name)
            .then_with(|| cmp_ignore_ascii_case(&a.rel_path, &b.rel_path)),
    }
}

fn build_folder_tree(
    root_name: &str,
    notes: &[NoteEntry],
    note_index: &HashMap<String, usize>,
    explicit_folders: &BTreeSet<String>,
    pins: &BTreeSet<String>,
    order: FileSortOrder,
) -> FolderNode {
    let mut root = FolderNode {
        name: root_name.to_string(),
        rel_path: String::new(),
        total_files: 0,
        latest_modified: 0,
        latest_created: 0,
        folders: Vec::new(),
        files: Vec::new(),
    };

    for folder_rel in explicit_folders {
        let parts: Vec<&str> = folder_rel.split('/').filter(|s| !s.is_empty()).collect();
        if !parts.is_empty() {
            ensure_folder_in_tree(&mut root, &parts, "");
        }
    }

    for note in notes {
        let parts: Vec<&str> = note.rel_path.split('/').collect();
        insert_into_tree(&mut root, &parts, &note.rel_path, "");
    }

    sort_and_count_tree(&mut root, notes, note_index, pins, order);
    root
}

fn ensure_folder_in_tree(node: &mut FolderNode, parts: &[&str], prefix: &str) {
    if parts.is_empty() {
        return;
    }
    let dir_name = parts[0];
    let next_prefix = if prefix.is_empty() {
        dir_name.to_string()
    } else {
        format!("{}/{}", prefix, dir_name)
    };
    let child = if let Some(existing) = node.folders.iter_mut().find(|f| f.name == dir_name) {
        existing
    } else {
        node.folders.push(FolderNode {
            name: dir_name.to_string(),
            rel_path: next_prefix.clone(),
            total_files: 0,
            latest_modified: 0,
            latest_created: 0,
            folders: Vec::new(),
            files: Vec::new(),
        });
        node.folders.last_mut().unwrap()
    };
    ensure_folder_in_tree(child, &parts[1..], &next_prefix);
}

fn insert_into_tree(node: &mut FolderNode, parts: &[&str], full_rel: &str, prefix: &str) {
    if parts.len() <= 1 {
        node.files.push(full_rel.to_string());
        return;
    }
    let dir_name = parts[0];
    let next_prefix = if prefix.is_empty() {
        dir_name.to_string()
    } else {
        format!("{}/{}", prefix, dir_name)
    };
    let child = if let Some(existing) = node.folders.iter_mut().find(|f| f.name == dir_name) {
        existing
    } else {
        node.folders.push(FolderNode {
            name: dir_name.to_string(),
            rel_path: next_prefix.clone(),
            total_files: 0,
            latest_modified: 0,
            latest_created: 0,
            folders: Vec::new(),
            files: Vec::new(),
        });
        node.folders.last_mut().unwrap()
    };
    insert_into_tree(child, &parts[1..], full_rel, &next_prefix);
}

fn sort_and_count_tree(
    node: &mut FolderNode,
    notes: &[NoteEntry],
    note_index: &HashMap<String, usize>,
    pins: &BTreeSet<String>,
    order: FileSortOrder,
) -> (usize, i64, i64) {
    let mut total = node.files.len();
    let mut max_mod = 0i64;
    let mut max_cre = 0i64;

    for rel in &node.files {
        if let Some(&idx) = note_index.get(rel) {
            max_mod = max_mod.max(notes[idx].modified_secs);
            max_cre = max_cre.max(notes[idx].created_secs);
        }
    }
    for f in &mut node.folders {
        let (sub_total, sub_mod, sub_cre) =
            sort_and_count_tree(f, notes, note_index, pins, order);
        total += sub_total;
        max_mod = max_mod.max(sub_mod);
        max_cre = max_cre.max(sub_cre);
    }

    node.files.sort_by(|a, b| {
        let na = note_index.get(a).and_then(|&i| notes.get(i));
        let nb = note_index.get(b).and_then(|&i| notes.get(i));
        match (na, nb) {
            (Some(a), Some(b)) => compare_notes(a, b, order, pins),
            _ => cmp_ignore_ascii_case(a, b),
        }
    });

    node.folders.sort_by(|a, b| match order {
        FileSortOrder::ModifiedDesc => b
            .latest_modified
            .cmp(&a.latest_modified)
            .then_with(|| b.latest_created.cmp(&a.latest_created))
            .then_with(|| cmp_ignore_ascii_case(&a.name, &b.name)),
        FileSortOrder::CreatedDesc => b
            .latest_created
            .cmp(&a.latest_created)
            .then_with(|| b.latest_modified.cmp(&a.latest_modified))
            .then_with(|| cmp_ignore_ascii_case(&a.name, &b.name)),
        FileSortOrder::NameAsc => cmp_ignore_ascii_case(&a.name, &b.name),
    });

    node.total_files = total;
    node.latest_modified = max_mod;
    node.latest_created = max_cre;
    (total, max_mod, max_cre)
}

pub fn format_now_timestamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

pub fn note_stem_from_filename(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".todo.md") && file_name.len() > 8 {
        return file_name[..file_name.len() - 8].to_string();
    }
    if lower.ends_with(".markdown") && file_name.len() > 9 {
        return file_name[..file_name.len() - 9].to_string();
    }
    if let Some(dot) = file_name.rfind('.') {
        if dot > 0 {
            return file_name[..dot].to_string();
        }
    }
    file_name.to_string()
}

fn format_yaml_scalar(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    let needs_quote = value.is_empty()
        || trimmed != value
        || matches!(
            lower.as_str(),
            "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~"
        )
        || value.chars().any(|c| {
            matches!(
                c,
                ':' | '#' | '"' | '\'' | '\n' | '\r' | '[' | ']' | '{' | '}' | ',' | '&' | '*'
                    | '!' | '|' | '>' | '%' | '@' | '`'
            )
        })
        || value.starts_with('-')
        || value.starts_with('?');
    if needs_quote {
        serde_json::to_string(value).unwrap_or_else(|_| format!("\"{}\"", value))
    } else {
        value.to_string()
    }
}

/// Build the default initial Markdown content for a newly created note with built-in YAML properties
/// (`title`, `created`, `updated`, and optional `tags`) plus an opening `# <stem>` heading.
pub fn build_new_note_content(stem: &str, tags: &[String]) -> String {
    let now = format_now_timestamp();
    let mut out = String::with_capacity(160);
    out.push_str("---\n");
    out.push_str(&format!("title: {}\n", format_yaml_scalar(stem)));
    out.push_str(&format!("created: {}\n", now));
    out.push_str(&format!("updated: {}\n", now));
    let clean_tags: Vec<String> = tags
        .iter()
        .map(|t| t.trim().trim_start_matches('#').to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if !clean_tags.is_empty() {
        out.push_str("tags:\n");
        for tag in &clean_tags {
            out.push_str(&format!("  - {}\n", format_yaml_scalar(tag)));
        }
    }
    out.push_str("---\n\n");
    out.push_str(&format!("# {}\n\n", stem));
    out
}

/// When renaming a note from `old_stem` to `new_stem`, update frontmatter `title:` (if it still
/// matches `old_stem` or is empty) and the opening `# <old_stem>` H1 heading, refreshing `updated:`.
pub fn sync_note_content_on_rename(
    content: &str,
    old_stem: &str,
    new_stem: &str,
    now_ts: &str,
) -> Option<String> {
    if old_stem.eq_ignore_ascii_case(new_stem) || new_stem.trim().is_empty() {
        return None;
    }
    let line_ending = if content.contains("\r\n") { "\r\n" } else { "\n" };
    let trailing_newline = content.ends_with('\n');
    let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();
    if lines.is_empty() {
        return None;
    }

    let mut fm_end: Option<usize> = None;
    if lines[0].trim() == "---" {
        for (i, line) in lines.iter().enumerate().skip(1) {
            if line.trim() == "---" || line.trim() == "..." {
                fm_end = Some(i);
                break;
            }
        }
    }

    let mut changed = false;
    let mut updated_line_idx: Option<usize> = None;

    if let Some(end_idx) = fm_end {
        for (i, line) in lines.iter_mut().enumerate().take(end_idx).skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                let key = k.trim();
                if key.eq_ignore_ascii_case("title") {
                    let val = v.trim().trim_matches('"').trim_matches('\'').trim();
                    if val.is_empty() || val.eq_ignore_ascii_case(old_stem.trim()) {
                        *line = format!("title: {}", format_yaml_scalar(new_stem));
                        changed = true;
                    }
                } else if key.eq_ignore_ascii_case("updated") {
                    updated_line_idx = Some(i);
                }
            }
        }
    }

    let body_start = fm_end.map(|i| i + 1).unwrap_or(0);
    for line in lines.iter_mut().skip(body_start) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            if rest.trim().eq_ignore_ascii_case(old_stem.trim()) {
                *line = format!("# {}", new_stem);
                changed = true;
            }
        }
        break;
    }

    if !changed {
        return None;
    }
    if let Some(idx) = updated_line_idx {
        lines[idx] = format!("updated: {}", now_ts);
    }

    let mut out = lines.join(line_ending);
    if trailing_newline {
        out.push_str(line_ending);
    }
    Some(out)
}

/// Refresh an existing `updated:` frontmatter line in-place when auto-saving a dirty Markdown note
/// (skips if the user's cursor is currently sitting on that exact line).
pub fn touch_updated_in_lines(lines: &mut [String], cursor_row: usize) -> bool {
    if lines.len() < 3 || lines[0].trim() != "---" {
        return false;
    }
    let mut fm_end = None;
    for (i, line) in lines.iter().enumerate().skip(1) {
        if line.trim() == "---" || line.trim() == "..." {
            fm_end = Some(i);
            break;
        }
    }
    let Some(end_idx) = fm_end else {
        return false;
    };
    for (i, line) in lines.iter_mut().enumerate().take(end_idx).skip(1) {
        if i == cursor_row {
            continue;
        }
        if let Some((k, _)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("updated") {
                let next = format!("updated: {}", format_now_timestamp());
                if *line != next {
                    *line = next;
                    return true;
                }
                return false;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_markdown_and_plain_text_and_bookmarks() {
        let tmp = std::env::temp_dir().join(format!("mid_vault_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(tmp.join("Sub")).unwrap();
        fs::write(
            tmp.join("hello.md"),
            "---\ntitle: Hello\ntags: [work]\n---\n# Hi #rust\n",
        )
        .unwrap();
        fs::write(tmp.join("Sub").join("plain.txt"), "Plain text note #ideas\n").unwrap();

        let mut vault = Vault::open(tmp.clone(), "assets".to_string());
        assert_eq!(vault.notes.len(), 2);
        assert!(vault.tags.contains_key("work"));
        assert!(vault.tags.contains_key("rust"));
        assert!(vault.tags.contains_key("ideas"));

        assert!(vault.toggle_bookmark("hello.md"));
        assert!(vault.bookmarks.contains("hello.md"));
        let reloaded = Vault::open(tmp.clone(), "assets".to_string());
        assert!(reloaded.bookmarks.contains("hello.md"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn two_phase_structure_scan_and_on_demand_load() {
        let tmp = std::env::temp_dir().join(format!("mid_vault_lazy_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("note.md"), "# Lazy Note\n#fast\n").unwrap();

        let mut vault = Vault::scan_structure(tmp.clone(), "assets".to_string());
        assert_eq!(vault.notes.len(), 1);
        assert!(!vault.notes[0].content_loaded);

        // On-demand read works immediately before background index finishes
        let content = vault.ensure_note_loaded("note.md").unwrap();
        assert!(content.contains("Lazy Note"));
        assert!(vault.tags.contains_key("fast"));
        assert_eq!(vault.resolve_note_link("note").as_deref(), Some("note.md"));
        assert_eq!(vault.resolve_note_link("NOTE").as_deref(), Some("note.md"));

        // Incremental tag update removes old tags and adds new tags
        vault
            .update_note_content("note.md", "# Lazy Note\n#updated\n".to_string())
            .unwrap();
        assert!(!vault.tags.contains_key("fast"));
        assert!(vault.tags.contains_key("updated"));

        // Instant untitled creation + rename changing extension (.md -> .txt)
        let created = vault.create_untitled_note(FileSortOrder::ModifiedDesc).unwrap();
        assert_eq!(created, "Untitled.md");
        let (renamed, kind) = vault
            .rename_note(&created, "scratch.txt", FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(renamed, "scratch.txt");
        assert_eq!(kind, NoteKind::PlainText);
        assert!(vault.note("scratch.txt").is_some());
        assert!(vault.note("Untitled.md").is_none());

        // Delete note cleans up disk, index, tags, and bookmarks
        vault.toggle_bookmark("note.md");
        assert!(vault.bookmarks.contains("note.md"));
        vault
            .delete_note("note.md", FileSortOrder::ModifiedDesc)
            .unwrap();
        assert!(vault.note("note.md").is_none());
        assert!(!tmp.join("note.md").exists());
        assert!(!vault.tags.contains_key("updated"));
        assert!(!vault.bookmarks.contains("note.md"));

        // Folder CRUD: create folder -> add note inside -> rename folder -> delete folder
        let folder = vault
            .create_folder(None, FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(folder, "New Folder");
        let child_note = vault
            .create_note_in_folder(Some(&folder), FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(child_note, "New Folder/Untitled.md");
        let renamed_folder = vault
            .rename_folder(&folder, "Projects", FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(renamed_folder, "Projects");
        assert!(vault.note("Projects/Untitled.md").is_some());
        let deleted = vault
            .delete_folder("Projects", FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(deleted, vec!["Projects/Untitled.md"]);
        assert!(vault.note("Projects/Untitled.md").is_none());
        assert!(!tmp.join("Projects").exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn pins_sort_first_txt_creation_and_wildcard_hiding() {
        let tmp = std::env::temp_dir().join(format!("mid_vault_pins_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("alpha.md"), "# Alpha").unwrap();
        fs::write(tmp.join("zeta.md"), "# Zeta").unwrap();

        let mut vault = Vault::open(tmp.clone(), "assets".to_string());
        let txt = vault
            .create_txt_in_folder(None, FileSortOrder::NameAsc)
            .unwrap();
        assert_eq!(txt, "Untitled.txt");
        assert_eq!(vault.note(&txt).unwrap().kind, NoteKind::PlainText);

        // Pin zeta.md -> persists in `vault.pins` (shown in dedicated Pinned section)
        // WITHOUT disturbing normal file sorting below (alpha.md stays first in NameAsc)
        assert!(vault.toggle_pin("zeta.md", FileSortOrder::NameAsc));
        assert!(vault.pins.contains("zeta.md"));
        assert_eq!(vault.tree.files.first().map(|s| s.as_str()), Some("alpha.md"));

        // Persist across reload
        let mut reloaded = Vault::open(tmp.clone(), "assets".to_string());
        reloaded.resort(FileSortOrder::NameAsc);
        assert!(reloaded.pins.contains("zeta.md"));
        assert_eq!(
            reloaded.tree.files.first().map(|s| s.as_str()),
            Some("alpha.md")
        );

        // Wildcard matching
        let patterns = vec!["*.tmp".to_string(), "_*".to_string(), "archive/*".to_string()];
        assert!(is_hidden_by_patterns("foo.tmp", "foo.tmp", &patterns));
        assert!(is_hidden_by_patterns("_drafts/a.md", "a.md", &patterns));
        assert!(is_hidden_by_patterns("archive/old.md", "old.md", &patterns));
        assert!(!is_hidden_by_patterns("notes/alpha.md", "alpha.md", &patterns));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn new_note_has_builtin_properties_tags_and_rename_syncs_heading() {
        let tmp = std::env::temp_dir().join(format!("mid_vault_props_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();

        let mut vault = Vault::open(tmp.clone(), "assets".to_string());
        let created = vault
            .create_note_in_folder_with_tags(
                None,
                &["project/alpha".to_string()],
                FileSortOrder::ModifiedDesc,
            )
            .unwrap();
        assert_eq!(created, "Untitled.md");
        let initial = vault.ensure_note_loaded(&created).unwrap();
        assert!(initial.contains("title: Untitled"));
        assert!(initial.contains("created: "));
        assert!(initial.contains("updated: "));
        assert!(initial.contains("  - project/alpha"));
        assert!(initial.contains("# Untitled"));
        assert!(vault.tags.contains_key("project/alpha"));

        let (renamed, kind) = vault
            .rename_note(&created, "Architecture Plan.md", FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(renamed, "Architecture Plan.md");
        assert_eq!(kind, NoteKind::Markdown);
        let after = fs::read_to_string(tmp.join("Architecture Plan.md")).unwrap();
        assert!(after.contains("title: Architecture Plan"));
        assert!(after.contains("# Architecture Plan"));
        assert!(!after.contains("# Untitled"));
        assert!(after.contains("  - project/alpha"));
        assert_eq!(vault.note(&renamed).unwrap().title, "Architecture Plan");
        assert_eq!(
            vault.tags.get("project/alpha").map(|v| v.as_slice()),
            Some(&["Architecture Plan.md".to_string()][..])
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn moves_note_into_folder_and_back_to_root_preserving_metadata() {
        let tmp = std::env::temp_dir().join(format!("mid_vault_move_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(tmp.join("Work")).unwrap();
        fs::create_dir_all(tmp.join("Archive")).unwrap();
        fs::write(
            tmp.join("Plan.md"),
            "---\ntitle: Plan\ntags:\n  - roadmap\n---\n\n# Plan\n",
        )
        .unwrap();
        fs::write(tmp.join("Archive/Plan.md"), "# Existing\n").unwrap();

        let mut vault = Vault::open(tmp.clone(), "assets".to_string());
        vault.toggle_bookmark("Plan.md");
        vault.toggle_pin("Plan.md", FileSortOrder::ModifiedDesc);

        // 1. Move root note -> Work/Plan.md
        let (moved, kind) = vault
            .move_note_to_folder("Plan.md", Some("Work"), FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(moved, "Work/Plan.md");
        assert_eq!(kind, NoteKind::Markdown);
        assert!(tmp.join("Work/Plan.md").exists());
        assert!(!tmp.join("Plan.md").exists());
        assert!(vault.bookmarks.contains("Work/Plan.md"));
        assert!(vault.pins.contains("Work/Plan.md"));
        assert_eq!(
            vault.tags.get("roadmap").map(|v| v.as_slice()),
            Some(&["Work/Plan.md".to_string()][..])
        );

        // 2. Reject collision when destination already has same filename
        assert!(
            vault
                .move_note_to_folder("Work/Plan.md", Some("Archive"), FileSortOrder::ModifiedDesc)
                .is_err()
        );

        // 3. Move Work/Plan.md -> vault root (None)
        let (back, _) = vault
            .move_note_to_folder("Work/Plan.md", None, FileSortOrder::ModifiedDesc)
            .unwrap();
        assert_eq!(back, "Plan.md");
        assert!(tmp.join("Plan.md").exists());
        assert!(!tmp.join("Work/Plan.md").exists());
        assert!(vault.bookmarks.contains("Plan.md"));
        assert!(vault.pins.contains("Plan.md"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
