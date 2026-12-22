use crate::i18n::Language;
use crate::parser::split_frontmatter;
use crate::todo::TodoStore;
use crate::vault::{NoteKind, Vault};
use regex::{Regex, RegexBuilder};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub use_regex: bool,
    pub yaml_only: bool,
    pub include_txt: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            use_regex: false,
            yaml_only: false,
            include_txt: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct LineMatch {
    pub line_number: usize, // 1-based
    pub line_text: String,
    /// Byte range `(start, end)` within `line_text` for highlighting the first match.
    pub match_range: Option<(usize, usize)>,
}

#[derive(Clone, Debug)]
pub struct FileSearchHit {
    pub rel_path: String,
    pub kind: NoteKind,
    pub matches: Vec<LineMatch>,
}

/// Zero-allocation ASCII case-insensitive substring search (`needle_lower` must be lowercase ASCII).
#[inline]
pub fn find_ascii_case_insensitive(haystack: &str, needle_lower: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle_lower.as_bytes();
    if n.is_empty() {
        return Some(0);
    }
    if n.len() > h.len() {
        return None;
    }
    let first = n[0];
    let limit = h.len() - n.len();
    let mut i = 0usize;
    while i <= limit {
        if h[i].to_ascii_lowercase() == first {
            let mut matched = true;
            for j in 1..n.len() {
                if h[i + j].to_ascii_lowercase() != n[j] {
                    matched = false;
                    break;
                }
            }
            if matched {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Simple, fast subsequence + boundary fuzzy score (higher is better; None means no match).
#[cfg(test)]
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = query.trim().to_lowercase();
    fuzzy_score_lower(&q, candidate)
}

/// Fast fuzzy score using a pre-lowercased query (zero heap allocation on ASCII candidates).
pub fn fuzzy_score_lower(q_lower: &str, candidate: &str) -> Option<i32> {
    if q_lower.is_empty() {
        return Some(0);
    }

    if q_lower.is_ascii() && candidate.is_ascii() {
        let qb = q_lower.as_bytes();
        let cb = candidate.as_bytes();
        if cb.len() == qb.len() && cb.eq_ignore_ascii_case(qb) {
            return Some(1000);
        }
        if cb.len() >= qb.len() && cb[..qb.len()].eq_ignore_ascii_case(qb) {
            return Some(750 - cb.len() as i32);
        }
        if let Some(pos) = find_ascii_case_insensitive(candidate, q_lower) {
            let boundary_bonus = if pos == 0
                || matches!(cb[pos - 1], b'/' | b' ' | b'-' | b'_' | b'.')
            {
                150
            } else {
                0
            };
            return Some(500 + boundary_bonus - pos as i32);
        }

        let mut qi = 0usize;
        let mut score = 0i32;
        let mut prev_match = false;
        let mut prev_b = b' ';
        for &raw_b in cb {
            let b = raw_b.to_ascii_lowercase();
            if qi < qb.len() && b == qb[qi] {
                score += 10;
                if prev_match {
                    score += 15;
                }
                if matches!(prev_b, b'/' | b' ' | b'-' | b'_' | b'.') {
                    score += 20;
                }
                qi += 1;
                prev_match = true;
            } else {
                prev_match = false;
            }
            prev_b = b;
        }
        return if qi == qb.len() {
            Some(score - cb.len() as i32 / 4)
        } else {
            None
        };
    }

    let c_lower = candidate.to_lowercase();
    if c_lower == q_lower {
        return Some(1000);
    }
    if c_lower.starts_with(q_lower) {
        return Some(750 - candidate.len() as i32);
    }
    if let Some(pos) = c_lower.find(q_lower) {
        let boundary_bonus = if pos == 0
            || matches!(
                c_lower.as_bytes()[pos - 1],
                b'/' | b' ' | b'-' | b'_' | b'.'
            ) {
            150
        } else {
            0
        };
        return Some(500 + boundary_bonus - pos as i32);
    }

    let mut q_iter = q_lower.chars().peekable();
    let mut score = 0i32;
    let mut prev_match = false;
    let mut prev_ch = ' ';

    for ch in c_lower.chars() {
        if q_iter.peek().copied() == Some(ch) {
            score += 10;
            if prev_match {
                score += 15;
            }
            if matches!(prev_ch, '/' | ' ' | '-' | '_' | '.') {
                score += 20;
            }
            q_iter.next();
            prev_match = true;
        } else {
            prev_match = false;
        }
        prev_ch = ch;
    }

    if q_iter.peek().is_none() {
        Some(score - candidate.len() as i32 / 4)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
pub struct SearchableNote {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub kind: NoteKind,
    pub content: Option<Arc<str>>,
    pub raw_yaml: Option<Arc<str>>,
}

/// O(N) lightweight snapshot using Arc::clone (zero text buffer copies on UI thread!).
pub fn build_search_snapshot(vault: &Vault) -> Vec<SearchableNote> {
    vault
        .notes
        .iter()
        .map(|n| SearchableNote {
            rel_path: n.rel_path.clone(),
            abs_path: n.abs_path.clone(),
            kind: n.kind,
            content: if n.content_loaded {
                Some(Arc::clone(&n.content))
            } else {
                None
            },
            raw_yaml: n.frontmatter.as_ref().map(|fm| Arc::from(fm.raw.as_str())),
        })
        .collect()
}

/// Perform quick global search off the UI thread across `.md`, `.txt`, and YAML metadata.
pub fn global_search_snapshot(
    notes: &[SearchableNote],
    query: &str,
    opts: &SearchOptions,
) -> Result<Vec<FileSearchHit>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }

    let compiled_re: Option<Regex> = if opts.use_regex {
        let re = RegexBuilder::new(q)
            .case_insensitive(!opts.case_sensitive)
            .build()
            .map_err(|e| format!("Invalid regex: {}", e))?;
        Some(re)
    } else {
        None
    };

    let q_lower = q.to_lowercase();
    let ascii_ci = !opts.case_sensitive && compiled_re.is_none() && q_lower.is_ascii();
    let mut results = Vec::new();

    for note in notes {
        if !opts.include_txt && note.kind == NoteKind::PlainText {
            continue;
        }

        let owned_text: String;
        let search_text: &str = if opts.yaml_only {
            if let Some(ref yaml) = note.raw_yaml {
                yaml.as_ref()
            } else if note.content.is_some() {
                continue;
            } else {
                let Ok(raw) = fs::read_to_string(&note.abs_path) else {
                    continue;
                };
                let (fm, _) = split_frontmatter(&raw);
                let Some(fm) = fm else {
                    continue;
                };
                owned_text = fm.raw;
                owned_text.as_str()
            }
        } else if let Some(ref cached) = note.content {
            cached.as_ref()
        } else {
            let Ok(raw) = fs::read_to_string(&note.abs_path) else {
                continue;
            };
            owned_text = raw;
            owned_text.as_str()
        };

        let mut matches = Vec::new();
        for (idx, line) in search_text.lines().enumerate() {
            let found_span: Option<(usize, usize)> = if let Some(ref re) = compiled_re {
                re.find(line).map(|m| (m.start(), m.end()))
            } else if opts.case_sensitive {
                line.find(q).map(|s| (s, s + q.len()))
            } else if ascii_ci && line.is_ascii() {
                find_ascii_case_insensitive(line, &q_lower).map(|s| (s, s + q_lower.len()))
            } else {
                let lower = line.to_lowercase();
                lower.find(&q_lower).map(|s| {
                    // Best-effort safe range if byte lengths match (always true for ASCII/BMP common cases)
                    if lower.len() == line.len()
                        && line.is_char_boundary(s)
                        && line.is_char_boundary(s + q_lower.len())
                    {
                        (s, s + q_lower.len())
                    } else {
                        (0, 0)
                    }
                })
            };

            if let Some((raw_start, raw_end)) = found_span {
                let trimmed = line.trim_start();
                let trim_offset = line.len() - trimmed.len();
                let trimmed_end = trimmed.trim_end();

                // Compute truncated snippet (<= 140 chars) preserving match visibility
                let snippet: String = trimmed_end.chars().take(140).collect();
                let match_range = if raw_end > raw_start && raw_start >= trim_offset {
                    let s = raw_start - trim_offset;
                    let e = (raw_end - trim_offset).min(snippet.len());
                    if s < e && snippet.is_char_boundary(s) && snippet.is_char_boundary(e) {
                        Some((s, e))
                    } else {
                        None
                    }
                } else {
                    None
                };

                matches.push(LineMatch {
                    line_number: idx + 1,
                    line_text: snippet,
                    match_range,
                });
                if matches.len() >= 25 {
                    break;
                }
            }
        }

        if !matches.is_empty() {
            results.push(FileSearchHit {
                rel_path: note.rel_path.clone(),
                kind: note.kind,
                matches,
            });
            if results.len() >= 200 {
                break;
            }
        }
    }

    Ok(results)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteItemKind {
    Action(PaletteAction),
    File(String),
    Tag(String),
    Todo(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteAction {
    OpenVault,
    PickAssetsFolder,
    NewMarkdownNote,
    DeleteActiveNote,
    ModeEdit,
    ModeDual,
    ModeView,
    ToggleVim,
    ToggleTheme,
    ToggleLanguage,
    ToggleBookmark,
    OpenTodos,
    OpenGlobalSearch,
    PasteClipboardImage,
    ReloadVault,
}

#[derive(Clone, Debug)]
pub struct PaletteItem {
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub shortcut: String,
    pub kind: PaletteItemKind,
    pub score: i32,
}

pub fn query_palette(
    vault: &Vault,
    todos: &TodoStore,
    raw_query: &str,
    lang: Language,
) -> Vec<PaletteItem> {
    let trimmed = raw_query.trim();
    let (filter_prefix, q) = if let Some(rest) = trimmed.strip_prefix('>') {
        (Some('>'), rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix('#') {
        (Some('#'), rest.trim())
    } else if let Some(rest) = trimmed.strip_prefix('@') {
        (Some('@'), rest.trim())
    } else {
        (None, trimmed)
    };

    let q_lower = q.to_lowercase();
    let mut items = Vec::new();

    if filter_prefix.is_none() || filter_prefix == Some('>') {
        let actions: [(&str, &str, &str, &str, PaletteAction); 15] = match lang {
            Language::En => [
                ("Open Obsidian Vault Folder...", "Choose a vault directory on disk", "Action", "Cmd+O", PaletteAction::OpenVault),
                ("Pick Image Assets Folder...", "Choose where pasted screenshots are saved", "Action", "", PaletteAction::PickAssetsFolder),
                ("New Note", "Create a new note and rename inline", "Action", "Cmd+N", PaletteAction::NewMarkdownNote),
                ("Delete Active Note...", "Move the active note to Trash / delete from vault", "Action", "", PaletteAction::DeleteActiveNote),
                ("Editor Mode: Edit", "Switch to distraction-free editor", "Mode", "Cmd+E", PaletteAction::ModeEdit),
                ("Editor Mode: Dual Column", "Side-by-side editor and live preview", "Mode", "Cmd+E", PaletteAction::ModeDual),
                ("Editor Mode: View", "Clean rendered Markdown reading view", "Mode", "Cmd+E", PaletteAction::ModeView),
                ("Toggle Vim Keybindings", "Switch between Vim modal and standard editing", "Editor", "", PaletteAction::ToggleVim),
                ("Toggle Dark / Light Theme", "Switch UI color theme", "Theme", "", PaletteAction::ToggleTheme),
                ("Switch Language (English / 简体中文)", "Change interface language", "Language", "", PaletteAction::ToggleLanguage),
                ("Toggle Bookmark on Active Note", "Pin/unpin note in Obsidian bookmarks", "Bookmark", "Cmd+D", PaletteAction::ToggleBookmark),
                ("Open Todos & Timeline", "Switch to color-tagged Todo List & Timeline", "View", "Cmd+T", PaletteAction::OpenTodos),
                ("Quick Global Search", "Search across all .md, .txt, and YAML", "Search", "Cmd+Shift+F", PaletteAction::OpenGlobalSearch),
                ("Paste Clipboard Image to Assets", "Save clipboard image into assets folder & insert link", "Assets", "Cmd+V", PaletteAction::PasteClipboardImage),
                ("Reload Vault", "Rescan files, tags, and bookmarks from disk", "Vault", "Cmd+R", PaletteAction::ReloadVault),
            ],
            Language::Zh => [
                ("打开 Obsidian 仓库目录…", "从磁盘选择本地仓库文件夹", "操作", "Cmd+O", PaletteAction::OpenVault),
                ("选择图片资源目录…", "设置剪贴板截图保存路径", "操作", "", PaletteAction::PickAssetsFolder),
                ("新建笔记", "立即创建新笔记并内联重命名", "操作", "Cmd+N", PaletteAction::NewMarkdownNote),
                ("删除当前笔记…", "将当前笔记移至废纸篓或从仓库删除", "操作", "", PaletteAction::DeleteActiveNote),
                ("编辑模式 (Edit)", "切换为纯编辑视图", "模式", "Cmd+E", PaletteAction::ModeEdit),
                ("双栏模式 (Dual)", "左右分栏编辑与实时预览", "模式", "Cmd+E", PaletteAction::ModeDual),
                ("预览模式 (View)", "切换为纯净 Markdown 阅读视图", "模式", "Cmd+E", PaletteAction::ModeView),
                ("开启/关闭 Vim 快捷键", "在 Vim 模式与标准编辑之间切换", "编辑器", "", PaletteAction::ToggleVim),
                ("切换深色 / 浅色主题", "切换界面配色外观", "主题", "", PaletteAction::ToggleTheme),
                ("切换语言 (简体中文 / English)", "切换界面显示语言", "语言", "", PaletteAction::ToggleLanguage),
                ("收藏/取消收藏当前笔记", "同步写入 Obsidian 书签", "收藏", "Cmd+D", PaletteAction::ToggleBookmark),
                ("打开待办与时间轴", "切换到彩色标签待办与时间轴视图", "视图", "Cmd+T", PaletteAction::OpenTodos),
                ("全局快速搜索", "搜索所有 .md、.txt 与 YAML 元数据", "搜索", "Cmd+Shift+F", PaletteAction::OpenGlobalSearch),
                ("粘贴剪贴板图片到资源目录", "保存剪贴板截图并插入 Markdown 链接", "资源", "Cmd+V", PaletteAction::PasteClipboardImage),
                ("重新加载仓库", "重新扫描磁盘文件、标签与收藏", "仓库", "Cmd+R", PaletteAction::ReloadVault),
            ],
        };

        for (title, sub, badge, sc, act) in actions {
            if let Some(score) = fuzzy_score_lower(&q_lower, title) {
                items.push(PaletteItem {
                    title: title.to_string(),
                    subtitle: sub.to_string(),
                    badge: badge.to_string(),
                    shortcut: sc.to_string(),
                    kind: PaletteItemKind::Action(act),
                    score: score + if filter_prefix == Some('>') { 100 } else { 0 },
                });
            }
        }
    }

    if filter_prefix.is_none() {
        let mut added_files = 0usize;
        for note in &vault.notes {
            if q_lower.is_empty() && added_files >= 20 {
                break;
            }
            let s1 = fuzzy_score_lower(&q_lower, &note.rel_path);
            let s2 = fuzzy_score_lower(&q_lower, &note.title);
            if let Some(score) = s1.into_iter().chain(s2).max() {
                items.push(PaletteItem {
                    title: note.file_name.clone(),
                    subtitle: note.rel_path.clone(),
                    badge: note.kind.label().to_string(),
                    shortcut: String::new(),
                    kind: PaletteItemKind::File(note.rel_path.clone()),
                    score: score + 20,
                });
                added_files += 1;
            }
        }
    }

    if filter_prefix.is_none() || filter_prefix == Some('#') {
        let mut added_tags = 0usize;
        let tag_badge = if lang == Language::Zh { "标签" } else { "Tag" };
        for (tag, files) in &vault.tags {
            if q_lower.is_empty() && added_tags >= 12 {
                break;
            }
            if let Some(score) = fuzzy_score_lower(&q_lower, tag) {
                let sub = if lang == Language::Zh {
                    format!("{} 篇笔记", files.len())
                } else {
                    format!("{} note(s)", files.len())
                };
                items.push(PaletteItem {
                    title: format!("#{}", tag),
                    subtitle: sub,
                    badge: tag_badge.to_string(),
                    shortcut: String::new(),
                    kind: PaletteItemKind::Tag(tag.clone()),
                    score,
                });
                added_tags += 1;
            }
        }
    }

    if filter_prefix.is_none() || filter_prefix == Some('@') {
        for todo in &todos.items {
            if let Some(score) = fuzzy_score_lower(&q_lower, &todo.title) {
                let badge = match (lang, todo.done) {
                    (Language::Zh, true) => "已完成",
                    (Language::Zh, false) => "待办",
                    (Language::En, true) => "Done",
                    (Language::En, false) => "Todo",
                };
                items.push(PaletteItem {
                    title: todo.title.clone(),
                    subtitle: format!("{} · {}", todo.category, todo.tags.join(", ")),
                    badge: badge.to_string(),
                    shortcut: String::new(),
                    kind: PaletteItemKind::Todo(todo.id.clone()),
                    score,
                });
            }
        }
    }

    items.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    items.truncate(30);
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_scoring_ranks_prefix_higher() {
        let s_prefix = fuzzy_score("arch", "architecture.md").unwrap();
        let s_subseq = fuzzy_score("arch", "a_really_cool_hat.md").unwrap();
        assert!(s_prefix > s_subseq);
        assert!(fuzzy_score("zzz", "architecture.md").is_none());
    }

    #[test]
    fn global_search_captures_match_highlight_ranges() {
        let notes = vec![SearchableNote {
            rel_path: "demo.md".into(),
            abs_path: PathBuf::from("demo.md"),
            kind: NoteKind::Markdown,
            content: Some(Arc::from("  Hello GPUI World\nSecond line\n")),
            raw_yaml: None,
        }];
        let hits = global_search_snapshot(&notes, "gpui", &SearchOptions::default()).unwrap();
        assert_eq!(hits.len(), 1);
        let m = &hits[0].matches[0];
        assert_eq!(m.line_number, 1);
        let (s, e) = m.match_range.expect("match range should exist");
        assert_eq!(&m.line_text[s..e], "GPUI");
    }
}
