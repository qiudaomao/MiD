use std::collections::VecDeque;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VimMode {
    Normal,
    Insert,
    Visual,
    Command,
}

impl VimMode {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Visual => "VISUAL",
            Self::Command => "COMMAND",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VimCommandResult {
    None,
    Save,
    QuitTab,
    SaveAndQuit,
    SwitchMode(&'static str),
    OpenTodos,
    Message(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditGroup {
    InsertChars,
    BackspaceChars,
}

#[derive(Clone, Debug)]
struct UndoSnapshot {
    lines: Vec<String>,
    row: usize,
    col: usize,
}

#[derive(Clone, Debug)]
pub struct VimBuffer {
    pub lines: Vec<String>,
    pub row: usize,
    pub col: usize,
    pub mode: VimMode,
    pub vim_enabled: bool,
    pub visual_anchor: Option<(usize, usize)>,
    pub command_line: String,
    pub marked_range: Option<Range<usize>>,
    pub command_marked_range: Option<Range<usize>>,
    pub pending_op: Option<char>,
    pub register: String,
    pub register_linewise: bool,
    pub dirty: bool,
    pub version: u64,
    pub status_hint: String,
    undo_stack: VecDeque<UndoSnapshot>,
    redo_stack: Vec<UndoSnapshot>,
    last_edit_group: Option<(EditGroup, usize)>,
}

impl VimBuffer {
    pub fn from_text(text: &str, vim_enabled: bool) -> Self {
        let mut lines: Vec<String> = text.lines().map(|l| l.to_string()).collect();
        if text.ends_with('\n') {
            lines.push(String::new());
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self {
            lines,
            row: 0,
            col: 0,
            mode: if vim_enabled {
                VimMode::Normal
            } else {
                VimMode::Insert
            },
            vim_enabled,
            visual_anchor: None,
            command_line: String::new(),
            marked_range: None,
            command_marked_range: None,
            pending_op: None,
            register: String::new(),
            register_linewise: false,
            dirty: false,
            version: 1,
            status_hint: String::new(),
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            last_edit_group: None,
        }
    }

    pub fn set_vim_enabled(&mut self, enabled: bool) {
        self.vim_enabled = enabled;
        self.pending_op = None;
        self.visual_anchor = None;
        self.command_line.clear();
        self.marked_range = None;
        self.command_marked_range = None;
        self.mode = if enabled {
            VimMode::Normal
        } else {
            VimMode::Insert
        };
        self.clamp_cursor();
    }

    pub fn accepts_ime_input(&self) -> bool {
        !self.vim_enabled || matches!(self.mode, VimMode::Insert | VimMode::Command)
    }

    pub fn ime_active_text(&self) -> &str {
        if self.vim_enabled && self.mode == VimMode::Command {
            &self.command_line
        } else {
            self.lines.get(self.row).map(|s| s.as_str()).unwrap_or("")
        }
    }

    pub fn ime_selection_byte_range(&self) -> Range<usize> {
        if self.vim_enabled && self.mode == VimMode::Command {
            let end = self.command_line.len();
            end..end
        } else {
            let line = self.lines.get(self.row).map(|s| s.as_str()).unwrap_or("");
            let b = Self::char_to_byte_idx(line, self.col);
            b..b
        }
    }

    pub fn ime_marked_range(&self) -> Option<Range<usize>> {
        if self.vim_enabled && self.mode == VimMode::Command {
            self.command_marked_range.clone()
        } else {
            self.marked_range.clone()
        }
    }

    pub fn ime_unmark(&mut self) {
        self.marked_range = None;
        self.command_marked_range = None;
    }

    fn clamp_byte(s: &str, idx: usize) -> usize {
        let mut i = idx.min(s.len());
        while i > 0 && !s.is_char_boundary(i) {
            i -= 1;
        }
        i
    }

    /// Commit text from OS IME / EntityInputHandler into the current line or Vim command line.
    pub fn ime_replace_text(&mut self, range_utf8: Option<Range<usize>>, new_text: &str) {
        if self.vim_enabled && self.mode == VimMode::Command {
            let range = range_utf8
                .or_else(|| self.command_marked_range.take())
                .unwrap_or_else(|| {
                    let end = self.command_line.len();
                    end..end
                });
            let s = Self::clamp_byte(&self.command_line, range.start);
            let e = Self::clamp_byte(&self.command_line, range.end).max(s);
            let clean = new_text.replace(['\r', '\n'], "");
            self.command_line.replace_range(s..e, &clean);
            self.command_marked_range = None;
            return;
        }

        let range = range_utf8
            .or_else(|| self.marked_range.take())
            .unwrap_or_else(|| self.ime_selection_byte_range());

        if new_text.contains('\n') || new_text.contains('\r') {
            self.push_undo();
            let s = Self::clamp_byte(&self.lines[self.row], range.start);
            let e = Self::clamp_byte(&self.lines[self.row], range.end).max(s);
            if s < e {
                self.lines[self.row].replace_range(s..e, "");
            }
            self.col = self.lines[self.row][..s].chars().count();
            self.marked_range = None;
            self.insert_str(new_text);
            return;
        }

        let breaks_word = new_text.chars().any(|c| c.is_whitespace());
        if breaks_word {
            self.push_undo();
        } else {
            self.push_undo_coalesced(EditGroup::InsertChars);
        }
        let line = &mut self.lines[self.row];
        let s = Self::clamp_byte(line, range.start);
        let e = Self::clamp_byte(line, range.end).max(s);
        line.replace_range(s..e, new_text);
        self.col = line[..s + new_text.len()].chars().count();
        self.marked_range = None;
        self.mark_mutated();
    }

    /// Update IME marked/composing text (e.g. Chinese pinyin) on the active line or command line.
    pub fn ime_replace_and_mark(
        &mut self,
        range_utf8: Option<Range<usize>>,
        new_text: &str,
        new_selected_utf8: Option<Range<usize>>,
    ) {
        if self.vim_enabled && self.mode == VimMode::Command {
            let range = range_utf8
                .or_else(|| self.command_marked_range.take())
                .unwrap_or_else(|| {
                    let end = self.command_line.len();
                    end..end
                });
            let s = Self::clamp_byte(&self.command_line, range.start);
            let e = Self::clamp_byte(&self.command_line, range.end).max(s);
            let clean = new_text.replace(['\r', '\n'], "");
            self.command_line.replace_range(s..e, &clean);
            self.command_marked_range = if clean.is_empty() {
                None
            } else {
                Some(s..s + clean.len())
            };
            return;
        }

        let was_marked = self.marked_range.is_some();
        let range = range_utf8
            .or_else(|| self.marked_range.take())
            .unwrap_or_else(|| self.ime_selection_byte_range());
        if !was_marked {
            self.push_undo_coalesced(EditGroup::InsertChars);
        }
        let clean = new_text.replace(['\r', '\n'], "");
        let line = &mut self.lines[self.row];
        let s = Self::clamp_byte(line, range.start);
        let e = Self::clamp_byte(line, range.end).max(s);
        line.replace_range(s..e, &clean);
        self.marked_range = if clean.is_empty() {
            None
        } else {
            Some(s..s + clean.len())
        };
        let target_byte = if let Some(sel) = new_selected_utf8 {
            Self::clamp_byte(line, s + sel.end)
        } else {
            s + clean.len()
        };
        self.col = line[..target_byte].chars().count();
        self.mark_mutated();
    }

    /// Replace the entire buffer text (e.g. after structured YAML property edits) while keeping undo history.
    pub fn replace_all_text(&mut self, new_text: &str) {
        self.push_undo();
        let mut lines: Vec<String> = new_text.lines().map(|l| l.to_string()).collect();
        if new_text.ends_with('\n') {
            lines.push(String::new());
        }
        if lines.is_empty() {
            lines.push(String::new());
        }
        self.lines = lines;
        self.marked_range = None;
        self.clamp_cursor();
        self.mark_mutated();
    }

    pub fn to_text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn word_count(&self) -> usize {
        self.lines
            .iter()
            .map(|l| l.split_whitespace().count())
            .sum()
    }

    pub fn set_cursor(&mut self, row: usize, col: usize) {
        self.row = row.min(self.lines.len().saturating_sub(1));
        self.col = col;
        self.clamp_cursor();
    }

    fn line_char_len(&self, row: usize) -> usize {
        self.lines
            .get(row)
            .map(|l| l.chars().count())
            .unwrap_or(0)
    }

    fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
        s.char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(s.len())
    }

    fn clamp_cursor(&mut self) {
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row = self.row.min(self.lines.len() - 1);
        let len = self.line_char_len(self.row);
        if self.vim_enabled && self.mode == VimMode::Normal {
            self.col = if len == 0 { 0 } else { self.col.min(len - 1) };
        } else {
            self.col = self.col.min(len);
        }
    }

    fn push_undo(&mut self) {
        self.last_edit_group = None;
        self.redo_stack.clear();
        self.undo_stack.push_back(UndoSnapshot {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
        });
        if self.undo_stack.len() > 100 {
            self.undo_stack.pop_front();
        }
    }

    /// Coalesced undo snapshot for consecutive single-char typing or backspacing on the same row.
    /// Avoids cloning the entire document on every single keystroke!
    fn push_undo_coalesced(&mut self, group: EditGroup) {
        if self.last_edit_group == Some((group, self.row)) && !self.undo_stack.is_empty() {
            return;
        }
        self.redo_stack.clear();
        self.undo_stack.push_back(UndoSnapshot {
            lines: self.lines.clone(),
            row: self.row,
            col: self.col,
        });
        if self.undo_stack.len() > 100 {
            self.undo_stack.pop_front();
        }
        self.last_edit_group = Some((group, self.row));
    }

    fn mark_mutated(&mut self) {
        self.dirty = true;
        self.version = self.version.wrapping_add(1);
    }

    pub fn undo(&mut self) {
        self.last_edit_group = None;
        if let Some(snap) = self.undo_stack.pop_back() {
            self.redo_stack.push(UndoSnapshot {
                lines: std::mem::replace(&mut self.lines, snap.lines),
                row: self.row,
                col: self.col,
            });
            self.row = snap.row;
            self.col = snap.col;
            self.mark_mutated();
            self.status_hint = "Undo".to_string();
            self.clamp_cursor();
        }
    }

    pub fn redo(&mut self) {
        self.last_edit_group = None;
        if let Some(snap) = self.redo_stack.pop() {
            self.undo_stack.push_back(UndoSnapshot {
                lines: std::mem::replace(&mut self.lines, snap.lines),
                row: self.row,
                col: self.col,
            });
            self.row = snap.row;
            self.col = snap.col;
            self.mark_mutated();
            self.status_hint = "Redo".to_string();
            self.clamp_cursor();
        }
    }

    /// Zero-allocation fast path for single-line text typing (coalesced undo).
    fn insert_inline_text(&mut self, text: &str) {
        let breaks_word = text.chars().any(|c| c.is_whitespace());
        if breaks_word {
            self.push_undo();
        } else {
            self.push_undo_coalesced(EditGroup::InsertChars);
        }
        let line = &mut self.lines[self.row];
        let byte_idx = Self::char_to_byte_idx(line, self.col);
        line.insert_str(byte_idx, text);
        self.col += text.chars().count();
        self.mark_mutated();
    }

    /// Insert arbitrary string (used for clipboard text or pasted image markdown links).
    pub fn insert_str(&mut self, text: &str) {
        self.push_undo();
        let norm = text.replace("\r\n", "\n");
        let parts: Vec<&str> = norm.split('\n').collect();
        let line = &mut self.lines[self.row];
        let byte_idx = Self::char_to_byte_idx(line, self.col);
        let tail = line.split_off(byte_idx);

        if parts.len() == 1 {
            line.push_str(parts[0]);
            self.col += parts[0].chars().count();
            line.push_str(&tail);
        } else {
            line.push_str(parts[0]);
            let mut insert_row = self.row + 1;
            for mid in &parts[1..parts.len() - 1] {
                self.lines.insert(insert_row, (*mid).to_string());
                insert_row += 1;
            }
            let last = parts[parts.len() - 1];
            let mut final_line = last.to_string();
            final_line.push_str(&tail);
            self.lines.insert(insert_row, final_line);
            self.row = insert_row;
            self.col = last.chars().count();
        }
        self.mark_mutated();
        self.clamp_cursor();
    }

    /// Handle a key event (key name + optional printable char + modifiers).
    #[cfg(test)]
    pub fn handle_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        shift: bool,
    ) -> VimCommandResult {
        self.handle_key_ext(key, key_char, ctrl, shift, false)
    }

    /// Extended key handler supporting Alt/Option word motions in Insert/Standard modes.
    pub fn handle_key_ext(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        shift: bool,
        alt: bool,
    ) -> VimCommandResult {
        self.handle_key_inner(key, key_char, ctrl, shift, alt, true).1
    }

    /// UI keydown handler that cooperates with OS IME / EntityInputHandler.
    /// Returns `(handled, command_result)`: when `handled == false`, printable characters are
    /// left unconsumed so macOS/Windows IME (`NSTextInputContext`) handles them cleanly.
    pub fn handle_key_ime(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        shift: bool,
        alt: bool,
    ) -> (bool, VimCommandResult) {
        self.handle_key_inner(key, key_char, ctrl, shift, alt, false)
    }

    fn handle_key_inner(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        shift: bool,
        alt: bool,
        insert_printable: bool,
    ) -> (bool, VimCommandResult) {
        self.status_hint.clear();

        if !self.vim_enabled {
            return self.handle_insert_key(key, key_char, ctrl, alt, insert_printable);
        }

        match self.mode {
            VimMode::Normal => (true, self.handle_normal_key(key, key_char, ctrl, shift)),
            VimMode::Insert => {
                if key == "escape" || (ctrl && (key == "[" || key == "c")) {
                    self.marked_range = None;
                    self.mode = VimMode::Normal;
                    self.last_edit_group = None;
                    self.col = self.col.saturating_sub(1);
                    self.clamp_cursor();
                    return (true, VimCommandResult::None);
                }
                self.handle_insert_key(key, key_char, ctrl, alt, insert_printable)
            }
            VimMode::Visual => (true, self.handle_visual_key(key, key_char, ctrl, shift)),
            VimMode::Command => self.handle_command_key(key, key_char, ctrl, insert_printable),
        }
    }

    fn handle_insert_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        alt: bool,
        insert_printable: bool,
    ) -> (bool, VimCommandResult) {
        if ctrl {
            return (false, VimCommandResult::None);
        }
        if alt {
            match key {
                "left" => {
                    self.last_edit_group = None;
                    self.move_word_backward();
                    return (true, VimCommandResult::None);
                }
                "right" => {
                    self.last_edit_group = None;
                    self.move_word_forward();
                    return (true, VimCommandResult::None);
                }
                "backspace" => {
                    if self.col > 0 {
                        self.push_undo();
                        let target_col = {
                            let chars: Vec<char> = self.lines[self.row].chars().collect();
                            let mut i = self.col.min(chars.len());
                            while i > 0 && chars[i - 1].is_whitespace() {
                                i -= 1;
                            }
                            while i > 0 && !chars[i - 1].is_whitespace() {
                                i -= 1;
                            }
                            i
                        };
                        let line = &mut self.lines[self.row];
                        let start = Self::char_to_byte_idx(line, target_col);
                        let end = Self::char_to_byte_idx(line, self.col);
                        line.replace_range(start..end, "");
                        self.col = target_col;
                        self.mark_mutated();
                    }
                    return (true, VimCommandResult::None);
                }
                _ => {}
            }
        }
        match key {
            "left" => {
                self.last_edit_group = None;
                if self.col > 0 {
                    self.col -= 1;
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.line_char_len(self.row);
                }
                (true, VimCommandResult::None)
            }
            "right" => {
                self.last_edit_group = None;
                let len = self.line_char_len(self.row);
                if self.col < len {
                    self.col += 1;
                } else if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
                (true, VimCommandResult::None)
            }
            "up" => {
                self.last_edit_group = None;
                self.row = self.row.saturating_sub(1);
                self.clamp_cursor();
                (true, VimCommandResult::None)
            }
            "down" => {
                self.last_edit_group = None;
                if self.row + 1 < self.lines.len() {
                    self.row += 1;
                }
                self.clamp_cursor();
                (true, VimCommandResult::None)
            }
            "home" => {
                self.last_edit_group = None;
                self.col = 0;
                (true, VimCommandResult::None)
            }
            "end" => {
                self.last_edit_group = None;
                self.col = self.line_char_len(self.row);
                (true, VimCommandResult::None)
            }
            "pageup" => {
                self.last_edit_group = None;
                self.row = self.row.saturating_sub(15);
                self.clamp_cursor();
                (true, VimCommandResult::None)
            }
            "pagedown" => {
                self.last_edit_group = None;
                self.row = (self.row + 15).min(self.lines.len().saturating_sub(1));
                self.clamp_cursor();
                (true, VimCommandResult::None)
            }
            "enter" => {
                self.push_undo();
                let line = &mut self.lines[self.row];
                let byte_idx = Self::char_to_byte_idx(line, self.col);
                let tail = line.split_off(byte_idx);
                self.row += 1;
                self.lines.insert(self.row, tail);
                self.col = 0;
                self.mark_mutated();
                (true, VimCommandResult::None)
            }
            "backspace" => {
                if self.col > 0 {
                    self.push_undo_coalesced(EditGroup::BackspaceChars);
                    let line = &mut self.lines[self.row];
                    let end = Self::char_to_byte_idx(line, self.col);
                    let start = Self::char_to_byte_idx(line, self.col - 1);
                    line.replace_range(start..end, "");
                    self.col -= 1;
                    self.mark_mutated();
                } else if self.row > 0 {
                    self.push_undo();
                    let cur = self.lines.remove(self.row);
                    self.row -= 1;
                    self.col = self.line_char_len(self.row);
                    self.lines[self.row].push_str(&cur);
                    self.mark_mutated();
                }
                (true, VimCommandResult::None)
            }
            "delete" => {
                let len = self.line_char_len(self.row);
                if self.col < len {
                    self.push_undo();
                    let line = &mut self.lines[self.row];
                    let start = Self::char_to_byte_idx(line, self.col);
                    let end = Self::char_to_byte_idx(line, self.col + 1);
                    line.replace_range(start..end, "");
                    self.mark_mutated();
                } else if self.row + 1 < self.lines.len() {
                    self.push_undo();
                    let next = self.lines.remove(self.row + 1);
                    self.lines[self.row].push_str(&next);
                    self.mark_mutated();
                }
                (true, VimCommandResult::None)
            }
            "tab" => {
                self.insert_inline_text("  ");
                (true, VimCommandResult::None)
            }
            _ => {
                if insert_printable {
                    if let Some(ch) = key_char {
                        if !ch.is_empty() && !ch.chars().all(|c| c.is_control()) {
                            if !ch.contains('\n') && !ch.contains('\r') {
                                self.insert_inline_text(ch);
                            } else {
                                self.insert_str(ch);
                            }
                            return (true, VimCommandResult::None);
                        }
                    }
                }
                (false, VimCommandResult::None)
            }
        }
    }

    fn handle_normal_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        _shift: bool,
    ) -> VimCommandResult {
        if ctrl {
            match key {
                "d" => {
                    self.row = (self.row + 12).min(self.lines.len().saturating_sub(1));
                    self.clamp_cursor();
                }
                "u" => {
                    self.row = self.row.saturating_sub(12);
                    self.clamp_cursor();
                }
                "r" => {
                    self.redo();
                }
                "c" | "[" => {
                    self.pending_op = None;
                }
                _ => {}
            }
            return VimCommandResult::None;
        }

        // Arrow keys work in normal mode too
        match key {
            "left" => {
                self.col = self.col.saturating_sub(1);
                return VimCommandResult::None;
            }
            "right" => {
                self.col += 1;
                self.clamp_cursor();
                return VimCommandResult::None;
            }
            "up" => {
                self.row = self.row.saturating_sub(1);
                self.clamp_cursor();
                return VimCommandResult::None;
            }
            "down" => {
                if self.row + 1 < self.lines.len() {
                    self.row += 1;
                }
                self.clamp_cursor();
                return VimCommandResult::None;
            }
            "escape" => {
                self.pending_op = None;
                return VimCommandResult::None;
            }
            _ => {}
        }

        let Some(ch_str) = key_char else {
            return VimCommandResult::None;
        };
        let Some(ch) = ch_str.chars().next() else {
            return VimCommandResult::None;
        };

        // Handle two-key Vim commands (dd, yy, gg, cc)
        if let Some(op) = self.pending_op.take() {
            match (op, ch) {
                ('d', 'd') => {
                    self.delete_current_line();
                    return VimCommandResult::None;
                }
                ('y', 'y') => {
                    self.register = self.lines[self.row].clone();
                    self.register_linewise = true;
                    self.status_hint = "Yanked line".to_string();
                    return VimCommandResult::None;
                }
                ('g', 'g') => {
                    self.row = 0;
                    self.col = 0;
                    self.clamp_cursor();
                    return VimCommandResult::None;
                }
                ('c', 'c') => {
                    self.push_undo();
                    self.register = self.lines[self.row].clone();
                    self.register_linewise = true;
                    self.lines[self.row].clear();
                    self.col = 0;
                    self.mode = VimMode::Insert;
                    self.mark_mutated();
                    return VimCommandResult::None;
                }
                ('r', rep) => {
                    let len = self.line_char_len(self.row);
                    if self.col < len {
                        self.push_undo();
                        let line = &mut self.lines[self.row];
                        let s = Self::char_to_byte_idx(line, self.col);
                        let e = Self::char_to_byte_idx(line, self.col + 1);
                        line.replace_range(s..e, &rep.to_string());
                        self.mark_mutated();
                    }
                    return VimCommandResult::None;
                }
                _ => return VimCommandResult::None,
            }
        }

        match ch {
            'h' => self.col = self.col.saturating_sub(1),
            'l' => {
                self.col += 1;
                self.clamp_cursor();
            }
            'k' => {
                self.row = self.row.saturating_sub(1);
                self.clamp_cursor();
            }
            'j' => {
                if self.row + 1 < self.lines.len() {
                    self.row += 1;
                }
                self.clamp_cursor();
            }
            '0' => self.col = 0,
            '^' => {
                let first_non_ws = self.lines[self.row]
                    .chars()
                    .position(|c| !c.is_whitespace())
                    .unwrap_or(0);
                self.col = first_non_ws;
            }
            '$' => {
                let len = self.line_char_len(self.row);
                self.col = len.saturating_sub(1);
            }
            'w' => self.move_word_forward(),
            'b' => self.move_word_backward(),
            'e' => self.move_word_end(),
            'G' => {
                self.row = self.lines.len().saturating_sub(1);
                self.clamp_cursor();
            }
            'g' | 'd' | 'y' | 'c' | 'r' => {
                self.pending_op = Some(ch);
            }
            'i' => {
                self.mode = VimMode::Insert;
            }
            'I' => {
                let first = self.lines[self.row]
                    .chars()
                    .position(|c| !c.is_whitespace())
                    .unwrap_or(0);
                self.col = first;
                self.mode = VimMode::Insert;
            }
            'a' => {
                let len = self.line_char_len(self.row);
                self.col = (self.col + 1).min(len);
                self.mode = VimMode::Insert;
            }
            'A' => {
                self.col = self.line_char_len(self.row);
                self.mode = VimMode::Insert;
            }
            'o' => {
                self.push_undo();
                self.row += 1;
                self.lines.insert(self.row, String::new());
                self.col = 0;
                self.mode = VimMode::Insert;
                self.mark_mutated();
            }
            'O' => {
                self.push_undo();
                self.lines.insert(self.row, String::new());
                self.col = 0;
                self.mode = VimMode::Insert;
                self.mark_mutated();
            }
            'x' => {
                let len = self.line_char_len(self.row);
                if self.col < len {
                    self.push_undo();
                    let line = &mut self.lines[self.row];
                    let s = Self::char_to_byte_idx(line, self.col);
                    let e = Self::char_to_byte_idx(line, self.col + 1);
                    self.register = line[s..e].to_string();
                    self.register_linewise = false;
                    line.replace_range(s..e, "");
                    self.mark_mutated();
                    self.clamp_cursor();
                }
            }
            'D' => {
                let len = self.line_char_len(self.row);
                if self.col < len {
                    self.push_undo();
                    let line = &mut self.lines[self.row];
                    let s = Self::char_to_byte_idx(line, self.col);
                    self.register = line.split_off(s);
                    self.register_linewise = false;
                    self.mark_mutated();
                    self.clamp_cursor();
                }
            }
            'C' => {
                self.push_undo();
                let line = &mut self.lines[self.row];
                let s = Self::char_to_byte_idx(line, self.col);
                self.register = line.split_off(s);
                self.register_linewise = false;
                self.mode = VimMode::Insert;
                self.mark_mutated();
            }
            'J' => {
                if self.row + 1 < self.lines.len() {
                    self.push_undo();
                    let next = self.lines.remove(self.row + 1);
                    let trimmed = next.trim_start();
                    if !self.lines[self.row].is_empty() && !trimmed.is_empty() {
                        self.lines[self.row].push(' ');
                    }
                    self.lines[self.row].push_str(trimmed);
                    self.mark_mutated();
                }
            }
            'p' => {
                if !self.register.is_empty() {
                    self.push_undo();
                    if self.register_linewise {
                        self.row += 1;
                        self.lines.insert(self.row, self.register.clone());
                        self.col = 0;
                    } else {
                        let len = self.line_char_len(self.row);
                        let pos = (self.col + 1).min(len);
                        let line = &mut self.lines[self.row];
                        let b = Self::char_to_byte_idx(line, pos);
                        line.insert_str(b, &self.register);
                        self.col = pos;
                    }
                    self.mark_mutated();
                    self.clamp_cursor();
                }
            }
            'P' => {
                if !self.register.is_empty() {
                    self.push_undo();
                    if self.register_linewise {
                        self.lines.insert(self.row, self.register.clone());
                        self.col = 0;
                    } else {
                        let line = &mut self.lines[self.row];
                        let b = Self::char_to_byte_idx(line, self.col);
                        line.insert_str(b, &self.register);
                    }
                    self.mark_mutated();
                    self.clamp_cursor();
                }
            }
            'u' => self.undo(),
            'v' | 'V' => {
                self.mode = VimMode::Visual;
                self.visual_anchor = Some((self.row, self.col));
            }
            ':' => {
                self.mode = VimMode::Command;
                self.command_line.clear();
            }
            _ => {}
        }

        VimCommandResult::None
    }

    fn handle_visual_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        _shift: bool,
    ) -> VimCommandResult {
        if key == "escape" || (ctrl && (key == "[" || key == "c")) {
            self.mode = VimMode::Normal;
            self.visual_anchor = None;
            return VimCommandResult::None;
        }
        let Some(ch) = key_char.and_then(|s| s.chars().next()) else {
            return VimCommandResult::None;
        };
        match ch {
            'h' => self.col = self.col.saturating_sub(1),
            'l' => {
                self.col += 1;
                self.clamp_cursor();
            }
            'k' => {
                self.row = self.row.saturating_sub(1);
                self.clamp_cursor();
            }
            'j' => {
                if self.row + 1 < self.lines.len() {
                    self.row += 1;
                }
                self.clamp_cursor();
            }
            'y' => {
                if let Some((ar, _)) = self.visual_anchor {
                    let (start, end) = if ar <= self.row {
                        (ar, self.row)
                    } else {
                        (self.row, ar)
                    };
                    self.register = self.lines[start..=end].join("\n");
                    self.register_linewise = true;
                    self.status_hint = format!("Yanked {} line(s)", end - start + 1);
                }
                self.mode = VimMode::Normal;
                self.visual_anchor = None;
            }
            'd' | 'x' => {
                if let Some((ar, _)) = self.visual_anchor {
                    self.push_undo();
                    let (start, end) = if ar <= self.row {
                        (ar, self.row)
                    } else {
                        (self.row, ar)
                    };
                    self.register = self.lines[start..=end].join("\n");
                    self.register_linewise = true;
                    self.lines.drain(start..=end);
                    if self.lines.is_empty() {
                        self.lines.push(String::new());
                    }
                    self.row = start.min(self.lines.len() - 1);
                    self.col = 0;
                    self.mark_mutated();
                }
                self.mode = VimMode::Normal;
                self.visual_anchor = None;
                self.clamp_cursor();
            }
            _ => {}
        }
        VimCommandResult::None
    }

    fn handle_command_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        ctrl: bool,
        insert_printable: bool,
    ) -> (bool, VimCommandResult) {
        if key == "escape" || (ctrl && (key == "[" || key == "c")) {
            self.mode = VimMode::Normal;
            self.command_line.clear();
            self.command_marked_range = None;
            return (true, VimCommandResult::None);
        }
        match key {
            "backspace" => {
                self.command_line.pop();
                if self.command_line.is_empty() {
                    self.mode = VimMode::Normal;
                }
                (true, VimCommandResult::None)
            }
            "enter" => {
                let cmd = self.command_line.trim().to_string();
                self.command_line.clear();
                self.command_marked_range = None;
                self.mode = VimMode::Normal;
                let res = match cmd.as_str() {
                    "w" => VimCommandResult::Save,
                    "q" | "q!" => VimCommandResult::QuitTab,
                    "wq" | "x" => VimCommandResult::SaveAndQuit,
                    "edit" => VimCommandResult::SwitchMode("edit"),
                    "dual" => VimCommandResult::SwitchMode("dual"),
                    "view" => VimCommandResult::SwitchMode("view"),
                    "todo" | "todos" => VimCommandResult::OpenTodos,
                    "" => VimCommandResult::None,
                    other => VimCommandResult::Message(format!("Unknown Vim command :{}", other)),
                };
                (true, res)
            }
            _ => {
                if insert_printable {
                    if let Some(ch) = key_char {
                        if !ch.chars().all(|c| c.is_control()) {
                            self.command_line.push_str(ch);
                            return (true, VimCommandResult::None);
                        }
                    }
                }
                (false, VimCommandResult::None)
            }
        }
    }

    fn delete_current_line(&mut self) {
        self.push_undo();
        self.register = self.lines.remove(self.row);
        self.register_linewise = true;
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        self.row = self.row.min(self.lines.len() - 1);
        self.col = 0;
        self.mark_mutated();
        self.clamp_cursor();
    }

    fn move_word_forward(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        let mut i = self.col;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        if i < chars.len() {
            self.col = i;
        } else if self.row + 1 < self.lines.len() {
            self.row += 1;
            self.col = 0;
        }
        self.clamp_cursor();
    }

    fn move_word_backward(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        if self.col == 0 {
            if self.row > 0 {
                self.row -= 1;
                self.col = self.line_char_len(self.row).saturating_sub(1);
            }
            return;
        }
        let mut i = self.col.saturating_sub(1);
        while i > 0 && chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i -= 1;
        }
        while i > 0 && chars.get(i - 1).is_some_and(|c| !c.is_whitespace()) {
            i -= 1;
        }
        self.col = i;
    }

    fn move_word_end(&mut self) {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        let mut i = self.col + 1;
        while i < chars.len() && chars[i].is_whitespace() {
            i += 1;
        }
        while i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            i += 1;
        }
        if i < chars.len() {
            self.col = i;
        }
        self.clamp_cursor();
    }

    pub fn is_line_visually_selected(&self, row: usize) -> bool {
        if self.mode != VimMode::Visual {
            return false;
        }
        let Some((ar, _)) = self.visual_anchor else {
            return false;
        };
        let (s, e) = if ar <= self.row {
            (ar, self.row)
        } else {
            (self.row, ar)
        };
        row >= s && row <= e
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vim_normal_insert_dd_yy_p_undo_command() {
        let mut buf = VimBuffer::from_text("hello world\nsecond line", true);
        assert_eq!(buf.mode, VimMode::Normal);

        // Move word forward -> "world"
        buf.handle_key("w", Some("w"), false, false);
        assert_eq!(buf.col, 6);

        // Enter insert mode, type "!", escape
        buf.handle_key("i", Some("i"), false, false);
        assert_eq!(buf.mode, VimMode::Insert);
        buf.handle_key("!", Some("!"), false, true);
        buf.handle_key("escape", None, false, false);
        assert_eq!(buf.mode, VimMode::Normal);
        assert_eq!(buf.lines[0], "hello !world");

        // dd deletes first line, p pastes below
        buf.handle_key("d", Some("d"), false, false);
        buf.handle_key("d", Some("d"), false, false);
        assert_eq!(buf.lines, vec!["second line"]);
        buf.handle_key("p", Some("p"), false, false);
        assert_eq!(buf.lines, vec!["second line", "hello !world"]);

        // Undo
        buf.handle_key("u", Some("u"), false, false);
        assert_eq!(buf.lines, vec!["second line"]);

        // :w command
        buf.handle_key(":", Some(":"), false, true);
        buf.handle_key("w", Some("w"), false, false);
        let res = buf.handle_key("enter", None, false, false);
        assert_eq!(res, VimCommandResult::Save);
    }

    #[test]
    fn vim_coalesced_typing_undo_redo_and_alt_word_delete() {
        let mut buf = VimBuffer::from_text("", false);
        for c in ["h", "e", "l", "l", "o"] {
            buf.handle_key_ext(c, Some(c), false, false, false);
        }
        assert_eq!(buf.lines[0], "hello");
        // Coalesced: 1 undo reverts the entire word "hello"
        buf.undo();
        assert_eq!(buf.lines[0], "");
        // Redo restores it
        buf.redo();
        assert_eq!(buf.lines[0], "hello");

        buf.handle_key_ext("space", Some(" "), false, false, false);
        for c in ["w", "o", "r", "l", "d"] {
            buf.handle_key_ext(c, Some(c), false, false, false);
        }
        assert_eq!(buf.lines[0], "hello world");

        // Alt+Backspace deletes "world"
        buf.handle_key_ext("backspace", None, false, false, true);
        assert_eq!(buf.lines[0], "hello ");
    }

    #[test]
    fn vim_ime_composing_and_chinese_commit() {
        let mut buf = VimBuffer::from_text("# 标题", false);
        buf.set_cursor(0, 4);

        // Simulate Pinyin composition: "ni" -> "nihao" -> commit "你好"
        buf.ime_replace_and_mark(None, "ni", None);
        assert_eq!(buf.lines[0], "# 标题ni");
        assert!(buf.marked_range.is_some());

        buf.ime_replace_and_mark(None, "nihao", None);
        assert_eq!(buf.lines[0], "# 标题nihao");

        buf.ime_replace_text(None, "你好");
        assert_eq!(buf.lines[0], "# 标题你好");
        assert!(buf.marked_range.is_none());
        assert_eq!(buf.col, 6);
    }

    #[test]
    fn vim_ctrl_c_exits_insert_visual_and_command_modes() {
        let mut buf = VimBuffer::from_text("hello world", true);
        assert_eq!(buf.mode, VimMode::Normal);

        // Insert -> Ctrl+C -> Normal
        buf.handle_key("i", Some("i"), false, false);
        assert_eq!(buf.mode, VimMode::Insert);
        buf.handle_key("c", Some("c"), true, false);
        assert_eq!(buf.mode, VimMode::Normal);

        // Visual -> Ctrl+C -> Normal
        buf.handle_key("v", Some("v"), false, false);
        assert_eq!(buf.mode, VimMode::Visual);
        buf.handle_key("c", Some("c"), true, false);
        assert_eq!(buf.mode, VimMode::Normal);

        // Command -> Ctrl+C -> Normal
        buf.handle_key(":", Some(":"), false, true);
        assert_eq!(buf.mode, VimMode::Command);
        buf.handle_key("c", Some("c"), true, false);
        assert_eq!(buf.mode, VimMode::Normal);
    }
}
