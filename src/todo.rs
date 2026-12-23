use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, TimeZone};
#[cfg(feature = "gui")]
use gpui::{Rgba, rgb};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
pub enum TodoColor {
    Red,
    Amber,
    Blue,
    Green,
    Purple,
    Pink,
    Slate,
}

impl TodoColor {
    pub const ALL: [TodoColor; 7] = [
        TodoColor::Red,
        TodoColor::Amber,
        TodoColor::Blue,
        TodoColor::Green,
        TodoColor::Purple,
        TodoColor::Pink,
        TodoColor::Slate,
    ];

    pub fn name(&self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Amber => "Amber",
            Self::Blue => "Blue",
            Self::Green => "Green",
            Self::Purple => "Purple",
            Self::Pink => "Pink",
            Self::Slate => "Slate",
        }
    }

    #[cfg(feature = "gui")]
    pub fn rgb(&self) -> Rgba {
        match self {
            Self::Red => rgb(0xf45d6d),
            Self::Amber => rgb(0xf5a623),
            Self::Blue => rgb(0x5e9cff),
            Self::Green => rgb(0x34d399),
            Self::Purple => rgb(0xa78bfa),
            Self::Pink => rgb(0xf472b6),
            Self::Slate => rgb(0x94a3b8),
        }
    }
}

pub const PRESET_TAGS: [&str; 4] = ["Emergency", "Important", "Hard", "Easy"];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    pub done: bool,
    pub color: TodoColor,
    pub category: String,
    pub tags: Vec<String>,
    /// Start timestamp (e.g., 3 days ago to now, today, or future scheduled start).
    pub start_time: DateTime<Local>,
    #[serde(default)]
    pub due_time: Option<DateTime<Local>>,
    #[serde(default)]
    pub notes: String,
}

impl TodoItem {
    pub fn new(
        title: String,
        color: TodoColor,
        category: String,
        tags: Vec<String>,
        start_time: DateTime<Local>,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            title,
            done: false,
            color,
            category,
            tags,
            start_time,
            due_time: None,
            notes: String::new(),
        }
    }

    pub fn urgency_rank(&self) -> u8 {
        let mut rank = 0u8;
        for t in &self.tags {
            match t.to_lowercase().as_str() {
                "emergency" | "urgent" => rank = rank.max(4),
                "important" => rank = rank.max(3),
                "hard" => rank = rank.max(2),
                "easy" => rank = rank.max(1),
                _ => {}
            }
        }
        rank
    }

    pub fn difficulty_rank(&self) -> u8 {
        let mut rank = 1u8;
        for t in &self.tags {
            match t.to_lowercase().as_str() {
                "hard" => rank = 3,
                "easy" => rank = 0,
                _ => {}
            }
        }
        rank
    }

    /// Format elapsed time from `start_time` to `now` (e.g. "+3d 2h", "+4h", "in 2d").
    pub fn relative_start_label(&self, now: DateTime<Local>) -> String {
        let diff = now.signed_duration_since(self.start_time);
        let mins = diff.num_minutes();
        if mins >= 0 {
            let days = mins / (60 * 24);
            let hours = (mins % (60 * 24)) / 60;
            if days > 0 {
                if hours > 0 {
                    format!("+{}d {}h", days, hours)
                } else {
                    format!("+{}d", days)
                }
            } else if hours > 0 {
                format!("+{}h", hours)
            } else {
                format!("+{}m", mins.max(0))
            }
        } else {
            let ahead = -mins;
            let days = ahead / (60 * 24);
            let hours = (ahead % (60 * 24)) / 60;
            if days > 0 {
                format!("in {}d", days)
            } else if hours > 0 {
                format!("in {}h", hours)
            } else {
                format!("in {}m", ahead)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoSort {
    StartTimeAsc,
    StartTimeDesc,
    PriorityDesc,
    DifficultyDesc,
    CategoryAsc,
    ColorAsc,
}

impl TodoSort {
    pub fn label(&self) -> &'static str {
        match self {
            Self::StartTimeAsc => "Start Time ↑ (Oldest)",
            Self::StartTimeDesc => "Start Time ↓ (Newest)",
            Self::PriorityDesc => "Priority (Emergency → Easy)",
            Self::DifficultyDesc => "Difficulty (Hard → Easy)",
            Self::CategoryAsc => "Category (A → Z)",
            Self::ColorAsc => "Color",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            Self::StartTimeAsc => Self::StartTimeDesc,
            Self::StartTimeDesc => Self::PriorityDesc,
            Self::PriorityDesc => Self::DifficultyDesc,
            Self::DifficultyDesc => Self::CategoryAsc,
            Self::CategoryAsc => Self::ColorAsc,
            Self::ColorAsc => Self::StartTimeAsc,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimelineZoom {
    Day,   // 3 days window (-2d .. +1d)
    Week,  // 7 days window (-5d .. +2d)
    Month, // 21 days window (-15d .. +6d)
}

impl TimelineZoom {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Day => "3-Day",
            Self::Week => "Week",
            Self::Month => "3-Week",
        }
    }

    pub fn span_days(&self) -> (i64, i64) {
        match self {
            Self::Day => (2, 1),
            Self::Week => (5, 2),
            Self::Month => (15, 6),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TimelineBar {
    pub start_frac: f32,
    pub end_frac: f32,
    pub is_future: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TodoFilePayload {
    items: Vec<TodoItem>,
}

#[derive(Clone, Debug)]
pub struct TodoStore {
    pub file_path: PathBuf,
    pub items: Vec<TodoItem>,
}

pub const DEFAULT_TODO_FILENAME: &str = "MiD.todo.md";

pub fn is_todo_md_path(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".todo.md")
}

impl TodoStore {
    /// Load a specific `xxx.todo.md` file from disk.
    /// Supports full MiD YAML metadata (`<!-- mid-todos-yaml ... -->`) and falls back to
    /// parsing standard Markdown `- [ ]` / `- [x]` checkboxes if the file was created/edited manually.
    pub fn load_from_file(file_path: PathBuf) -> Self {
        let items = if let Ok(raw) = fs::read_to_string(&file_path) {
            parse_todos_from_md(&raw).unwrap_or_else(|| parse_markdown_checkbox_todos(&raw))
        } else {
            Vec::new()
        };
        Self { file_path, items }
    }

    pub fn load_for_vault(vault_root: &Path) -> Self {
        // 1. Prefer `MiD.todo.md` if present
        let primary = vault_root.join(DEFAULT_TODO_FILENAME);
        if primary.exists() {
            return Self::load_from_file(primary);
        }

        // 2. Migrate legacy `MiD-Todos.md` into `MiD.todo.md` if present
        let legacy = vault_root.join("MiD-Todos.md");
        if let Ok(raw) = fs::read_to_string(&legacy) {
            if let Some(items) = parse_todos_from_md(&raw) {
                let store = Self {
                    file_path: primary,
                    items,
                };
                store.save();
                return store;
            }
        }

        // 3. Seed starter items into `MiD.todo.md` so the user immediately sees color tags & timeline bars
        let now = Local::now();
        let starter = vec![
            TodoItem::new(
                "Review Obsidian vault & bookmark key notes".to_string(),
                TodoColor::Red,
                "Work".to_string(),
                vec!["Emergency".to_string(), "Important".to_string()],
                now - Duration::days(3) - Duration::hours(2),
            ),
            TodoItem::new(
                "Configure image assets folder for clipboard paste".to_string(),
                TodoColor::Amber,
                "Work".to_string(),
                vec!["Important".to_string(), "Easy".to_string()],
                now - Duration::days(1) - Duration::hours(5),
            ),
            TodoItem::new(
                "Draft architecture spec in Dual-Column Vim mode".to_string(),
                TodoColor::Purple,
                "Engineering".to_string(),
                vec!["Hard".to_string(), "Important".to_string()],
                now - Duration::hours(8),
            ),
            TodoItem::new(
                "Organize plain-text scratch notes with #tags".to_string(),
                TodoColor::Green,
                "Personal".to_string(),
                vec!["Easy".to_string()],
                now + Duration::days(1),
            ),
        ];

        let store = Self {
            file_path: primary,
            items: starter,
        };
        store.save();
        store
    }

    pub fn display_title(&self) -> String {
        let name = self
            .file_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(DEFAULT_TODO_FILENAME);
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".todo.md") && name.len() > 8 {
            name[..name.len() - 8].to_string()
        } else {
            name.trim_end_matches(".md").to_string()
        }
    }

    pub fn render_markdown(&self) -> String {
        let payload = TodoFilePayload {
            items: self.items.clone(),
        };
        let yaml = serde_yaml::to_string(&payload).unwrap_or_default();
        let title = self.display_title();
        let mut md = format!(
            "---\ntitle: {}\ntags:\n  - todo\n---\n\n# {}\n\n",
            title, title
        );
        for item in &self.items {
            let check = if item.done { "x" } else { " " };
            let tags = item
                .tags
                .iter()
                .map(|t| format!("#{}", t))
                .collect::<Vec<_>>()
                .join(" ");
            md.push_str(&format!(
                "- [{}] **{}** ({}) {} — Start: `{}`\n",
                check,
                item.title,
                item.category,
                tags,
                item.start_time.format("%Y-%m-%d %H:%M")
            ));
        }
        md.push_str("\n<!-- mid-todos-yaml\n");
        md.push_str(&yaml);
        md.push_str("-->\n");
        md
    }

    pub fn save(&self) {
        if let Some(parent) = self.file_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let md = self.render_markdown();
        let _ = fs::write(&self.file_path, md);
    }

    pub fn add(&mut self, item: TodoItem) {
        self.items.push(item);
        self.save();
    }

    pub fn get(&self, id: &str) -> Option<&TodoItem> {
        self.items.iter().find(|i| i.id == id)
    }

    pub fn update_item(
        &mut self,
        id: &str,
        title: String,
        category: String,
        tags: Vec<String>,
        color: TodoColor,
    ) -> bool {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            let trimmed = title.trim();
            if !trimmed.is_empty() {
                item.title = trimmed.to_string();
            }
            item.category = category.trim().to_string();
            item.tags = tags;
            item.color = color;
            self.save();
            return true;
        }
        false
    }

    pub fn set_category(&mut self, id: &str, category: String) -> bool {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.category = category.trim().to_string();
            self.save();
            return true;
        }
        false
    }

    pub fn toggle_tag(&mut self, id: &str, tag: &str) -> bool {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            if let Some(pos) = item.tags.iter().position(|t| t.eq_ignore_ascii_case(tag)) {
                item.tags.remove(pos);
            } else {
                item.tags.push(tag.to_string());
            }
            self.save();
            return true;
        }
        false
    }

    pub fn toggle_done(&mut self, id: &str) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.done = !item.done;
            self.save();
        }
    }

    pub fn delete(&mut self, id: &str) {
        self.items.retain(|i| i.id != id);
        self.save();
    }

    pub fn shift_start_days(&mut self, id: &str, days: i64) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.start_time = item.start_time + Duration::days(days);
            self.save();
        }
    }

    pub fn cycle_color(&mut self, id: &str) {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            let idx = TodoColor::ALL
                .iter()
                .position(|c| *c == item.color)
                .unwrap_or(0);
            item.color = TodoColor::ALL[(idx + 1) % TodoColor::ALL.len()];
            self.save();
        }
    }

    pub fn categories(&self) -> Vec<String> {
        let mut cats: Vec<String> = self
            .items
            .iter()
            .map(|i| i.category.clone())
            .filter(|c| !c.is_empty())
            .collect();
        cats.sort();
        cats.dedup();
        cats
    }

    pub fn completion_stats(&self) -> (usize, usize) {
        let mut active = 0usize;
        let mut done = 0usize;
        for item in &self.items {
            if item.done {
                done += 1;
            } else {
                active += 1;
            }
        }
        (active, done)
    }

    /// Zero-clone filtered & sorted indices into `self.items`.
    pub fn filtered_sorted_indices(
        &self,
        category_filter: Option<&str>,
        tag_filter: Option<&str>,
        show_done: bool,
        sort: TodoSort,
    ) -> Vec<usize> {
        let mut indices: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| show_done || !item.done)
            .filter(|(_, item)| {
                category_filter.is_none_or(|cat| item.category.eq_ignore_ascii_case(cat))
            })
            .filter(|(_, item)| {
                tag_filter.is_none_or(|tag| {
                    item.tags.iter().any(|t| t.eq_ignore_ascii_case(tag))
                })
            })
            .map(|(idx, _)| idx)
            .collect();

        indices.sort_by(|&ia, &ib| {
            let a = &self.items[ia];
            let b = &self.items[ib];
            a.done.cmp(&b.done).then_with(|| match sort {
                TodoSort::StartTimeAsc => a.start_time.cmp(&b.start_time),
                TodoSort::StartTimeDesc => b.start_time.cmp(&a.start_time),
                TodoSort::PriorityDesc => b
                    .urgency_rank()
                    .cmp(&a.urgency_rank())
                    .then_with(|| a.start_time.cmp(&b.start_time)),
                TodoSort::DifficultyDesc => b
                    .difficulty_rank()
                    .cmp(&a.difficulty_rank())
                    .then_with(|| b.urgency_rank().cmp(&a.urgency_rank())),
                TodoSort::CategoryAsc => crate::vault::cmp_ignore_ascii_case(&a.category, &b.category)
                    .then_with(|| a.start_time.cmp(&b.start_time)),
                TodoSort::ColorAsc => a
                    .color
                    .cmp(&b.color)
                    .then_with(|| a.start_time.cmp(&b.start_time)),
            })
        });

        indices
    }

    #[allow(dead_code)]
    pub fn filtered_sorted(
        &self,
        category_filter: Option<&str>,
        tag_filter: Option<&str>,
        show_done: bool,
        sort: TodoSort,
    ) -> Vec<TodoItem> {
        self.filtered_sorted_indices(category_filter, tag_filter, show_done, sort)
            .into_iter()
            .map(|i| self.items[i].clone())
            .collect()
    }
}

/// Compute horizontal timeline bar position in `0.0..=1.0` for a zoom window centered around `now`.
pub fn compute_timeline_bar(
    item: &TodoItem,
    now: DateTime<Local>,
    zoom: TimelineZoom,
) -> (TimelineBar, f32) {
    let (past_days, future_days) = zoom.span_days();
    let window_start = now - Duration::days(past_days);
    let window_end = now + Duration::days(future_days);
    let total_secs = (window_end - window_start).num_seconds().max(1) as f32;

    let to_frac = |dt: DateTime<Local>| -> f32 {
        let secs = (dt - window_start).num_seconds() as f32;
        (secs / total_secs).clamp(0.0, 1.0)
    };

    let now_frac = to_frac(now);
    let is_future = item.start_time > now;

    let (start_frac, end_frac) = if is_future {
        let s = to_frac(item.start_time);
        let default_end = item.due_time.unwrap_or(item.start_time + Duration::days(1));
        let e = to_frac(default_end).max((s + 0.04).min(1.0));
        (s, e)
    } else {
        let s = to_frac(item.start_time);
        let end_dt = item.due_time.unwrap_or(now);
        let e = to_frac(end_dt).max((s + 0.03).min(1.0));
        (s, e)
    };

    (
        TimelineBar {
            start_frac,
            end_frac,
            is_future,
        },
        now_frac,
    )
}

/// Parse user-entered start time string: supports `-3d`, `+2d`, `-5h`, `now`, `today`, `yesterday`, or `YYYY-MM-DD`.
pub fn parse_start_time_input(input: &str, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let s = input.trim().to_lowercase();
    if s.is_empty() || s == "now" || s == "today" {
        return Some(now);
    }
    if s == "yesterday" {
        return Some(now - Duration::days(1));
    }
    if s == "tomorrow" {
        return Some(now + Duration::days(1));
    }
    if let Some(num_str) = s.strip_suffix('d') {
        if let Ok(days) = num_str.trim().parse::<i64>() {
            return Some(now + Duration::days(days));
        }
    }
    if let Some(num_str) = s.strip_suffix('h') {
        if let Ok(hours) = num_str.trim().parse::<i64>() {
            return Some(now + Duration::hours(hours));
        }
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M") {
        return Local.from_local_datetime(&dt).single();
    }
    if let Ok(d) = NaiveDate::parse_from_str(&s, "%Y-%m-%d") {
        let dt = d.and_hms_opt(9, 0, 0)?;
        return Local.from_local_datetime(&dt).single();
    }
    None
}

fn parse_todos_from_md(raw: &str) -> Option<Vec<TodoItem>> {
    let start_marker = "<!-- mid-todos-yaml\n";
    let start = raw.find(start_marker)? + start_marker.len();
    let rest = &raw[start..];
    let end = rest.find("-->")?;
    let yaml_str = &rest[..end];
    let payload: TodoFilePayload = serde_yaml::from_str(yaml_str).ok()?;
    Some(payload.items)
}

/// Fallback parser for hand-written `xxx.todo.md` files containing standard Markdown task items.
fn parse_markdown_checkbox_todos(raw: &str) -> Vec<TodoItem> {
    let now = Local::now();
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        let (done, rest) = if let Some(r) = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("* [ ] "))
        {
            (false, r)
        } else if let Some(r) = trimmed
            .strip_prefix("- [x] ")
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| trimmed.strip_prefix("* [x] "))
            .or_else(|| trimmed.strip_prefix("* [X] "))
        {
            (true, r)
        } else {
            continue;
        };

        let mut tags = Vec::new();
        let mut title_parts = Vec::new();
        for tok in rest.split_whitespace() {
            if let Some(t) = tok.strip_prefix('#') {
                let clean = t.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-');
                if !clean.is_empty() {
                    tags.push(clean.to_string());
                    continue;
                }
            }
            title_parts.push(tok);
        }
        let title = title_parts.join(" ").trim().to_string();
        if title.is_empty() {
            continue;
        }
        let mut item = TodoItem::new(title, TodoColor::Blue, "General".to_string(), tags, now);
        item.done = done;
        out.push(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_todo_md_naming_and_parses_checkbox_fallback() {
        assert!(is_todo_md_path("work.todo.md"));
        assert!(is_todo_md_path("Projects/Q1.TODO.MD"));
        assert!(!is_todo_md_path("notes.md"));
        assert!(!is_todo_md_path("todo.txt"));

        let parsed = parse_markdown_checkbox_todos(
            "# Sprint\n- [ ] Ship CJK IME #Important\n- [x] Fix corners #Easy\n",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].title, "Ship CJK IME");
        assert!(!parsed[0].done);
        assert_eq!(parsed[0].tags, vec!["Important"]);
        assert_eq!(parsed[1].title, "Fix corners");
        assert!(parsed[1].done);
    }

    #[test]
    fn sorts_and_parses_relative_start_times() {
        let now = Local::now();
        let dt = parse_start_time_input("-3d", now).unwrap();
        assert_eq!((now - dt).num_days(), 3);

        let item = TodoItem::new(
            "Urgent bug".into(),
            TodoColor::Red,
            "Work".into(),
            vec!["Emergency".into(), "Hard".into()],
            now - Duration::days(3),
        );
        assert_eq!(item.urgency_rank(), 4);
        assert_eq!(item.difficulty_rank(), 3);
        assert!(item.relative_start_label(now).starts_with("+3d"));

        let (bar, now_frac) = compute_timeline_bar(&item, now, TimelineZoom::Week);
        assert!(!bar.is_future);
        assert!(bar.start_frac < now_frac);
        assert!((bar.end_frac - now_frac).abs() < 0.05);
    }
}
