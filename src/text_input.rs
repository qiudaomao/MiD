use crate::theme::Theme;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// Native-feeling single-line or multi-line text input state supporting:
/// - Mouse click-to-position cursor, drag-to-select, Shift+Click extend,
///   double-click word select, triple-click select-all via GPUI `TextLayout` hit-testing
/// - Arrow-key cursor movement (including Up/Down across lines when `multiline` is true),
///   Shift selection, Alt/Option word navigation, Cmd/Ctrl+Left/Right/Home/End
/// - Backspace, forward Delete, word/line delete
/// - Full macOS/Windows CJK IME marked/composing text
#[derive(Clone)]
pub struct TextInputState {
    pub text: String,
    /// Cursor position as a character index (`0..=self.char_len()`).
    pub cursor: usize,
    /// Optional selection anchor as a character index.
    pub anchor: Option<usize>,
    /// Active IME marked/composing range as UTF-8 byte range within `self.text`.
    pub marked_range: Option<Range<usize>>,
    /// Allow `\n` newlines (e.g. Shift+Enter in AI Chat composer).
    pub multiline: bool,
    /// Latest painted `TextLayout` for pixel-exact mouse click/drag hit-testing.
    layout: Rc<RefCell<Option<TextLayout>>>,
}

impl std::fmt::Debug for TextInputState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextInputState")
            .field("text", &self.text)
            .field("cursor", &self.cursor)
            .field("anchor", &self.anchor)
            .field("multiline", &self.multiline)
            .finish()
    }
}

impl Default for TextInputState {
    fn default() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            anchor: None,
            marked_range: None,
            multiline: false,
            layout: Rc::new(RefCell::new(None)),
        }
    }
}

impl TextInputState {
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let cursor = text.chars().count();
        Self {
            text,
            cursor,
            anchor: None,
            marked_range: None,
            multiline: false,
            layout: Rc::new(RefCell::new(None)),
        }
    }

    pub fn new_multiline(initial: impl Into<String>) -> Self {
        let mut s = Self::new(initial);
        s.multiline = true;
        s
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = None;
        self.marked_range = None;
    }

    pub fn set_text(&mut self, value: impl Into<String>) {
        self.text = value.into();
        self.cursor = self.char_len();
        self.anchor = None;
        self.marked_range = None;
    }

    /// Set text and pre-select `[start_char..end_char]` (e.g. stem of `Untitled.md`).
    pub fn set_text_with_selection(
        &mut self,
        value: impl Into<String>,
        start_char: usize,
        end_char: usize,
    ) {
        self.text = value.into();
        let len = self.char_len();
        let s = start_char.min(len);
        let e = end_char.min(len);
        self.anchor = if s != e { Some(s) } else { None };
        self.cursor = e;
        self.marked_range = None;
    }

    pub fn selection_byte_range(&self) -> Range<usize> {
        if let Some(r) = self.selection_char_range() {
            char_to_byte(&self.text, r.start)..char_to_byte(&self.text, r.end)
        } else {
            let b = char_to_byte(&self.text, self.cursor);
            b..b
        }
    }

    fn sanitize_inserted(&self, raw: &str) -> String {
        if self.multiline {
            raw.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            raw.replace(['\r', '\n'], " ")
        }
    }

    /// Replace a UTF-8 byte range (or current marked/selected range when `None`) with committed text.
    pub fn ime_replace_text(&mut self, range_utf8: Option<Range<usize>>, new_text: &str) {
        let range = range_utf8
            .or_else(|| self.marked_range.take())
            .unwrap_or_else(|| self.selection_byte_range());
        let s = clamp_byte(&self.text, range.start);
        let e = clamp_byte(&self.text, range.end).max(s);
        let clean = self.sanitize_inserted(new_text);
        self.text.replace_range(s..e, &clean);
        self.cursor = byte_to_char(&self.text, s + clean.len());
        self.anchor = None;
        self.marked_range = None;
    }

    /// Replace a UTF-8 byte range with IME marked/composing text (e.g. Chinese pinyin `ni'hao`).
    pub fn ime_replace_and_mark(
        &mut self,
        range_utf8: Option<Range<usize>>,
        new_text: &str,
        new_selected_utf8: Option<Range<usize>>,
    ) {
        let range = range_utf8
            .or_else(|| self.marked_range.take())
            .unwrap_or_else(|| self.selection_byte_range());
        let s = clamp_byte(&self.text, range.start);
        let e = clamp_byte(&self.text, range.end).max(s);
        let clean = self.sanitize_inserted(new_text);
        self.text.replace_range(s..e, &clean);
        if !clean.is_empty() {
            self.marked_range = Some(s..s + clean.len());
        } else {
            self.marked_range = None;
        }
        if let Some(sel) = new_selected_utf8 {
            let sel_s = byte_to_char(&self.text, clamp_byte(&self.text, s + sel.start));
            let sel_e = byte_to_char(&self.text, clamp_byte(&self.text, s + sel.end));
            self.cursor = sel_e;
            self.anchor = if sel_s != sel_e { Some(sel_s) } else { None };
        } else {
            self.cursor = byte_to_char(&self.text, s + clean.len());
            self.anchor = None;
        }
    }

    pub fn unmark(&mut self) {
        self.marked_range = None;
    }

    pub fn select_all(&mut self) {
        let len = self.char_len();
        if len > 0 {
            self.anchor = Some(0);
            self.cursor = len;
        }
    }

    pub fn selection_char_range(&self) -> Option<Range<usize>> {
        let a = self.anchor?;
        let len = self.char_len();
        let c = self.cursor.min(len);
        let a = a.min(len);
        if a == c {
            None
        } else if a < c {
            Some(a..c)
        } else {
            Some(c..a)
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let range = self.selection_char_range()?;
        let s = char_to_byte(&self.text, range.start);
        let e = char_to_byte(&self.text, range.end);
        Some(self.text[s..e].to_string())
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some(range) = self.selection_char_range() else {
            return false;
        };
        let s = char_to_byte(&self.text, range.start);
        let e = char_to_byte(&self.text, range.end);
        self.text.replace_range(s..e, "");
        self.cursor = range.start;
        self.anchor = None;
        true
    }

    pub fn insert_str(&mut self, s: &str) {
        let clean = self.sanitize_inserted(s);
        self.delete_selection();
        let byte_idx = char_to_byte(&self.text, self.cursor);
        self.text.insert_str(byte_idx, &clean);
        self.cursor += clean.chars().count();
        self.anchor = None;
    }

    pub fn insert_newline(&mut self) {
        if !self.multiline {
            return;
        }
        self.delete_selection();
        let byte_idx = char_to_byte(&self.text, self.cursor);
        self.text.insert(byte_idx, '\n');
        self.cursor += 1;
        self.anchor = None;
    }

    /// Hit-test a window mouse position against the latest painted `TextLayout`,
    /// returning the closest character index in `0..=self.char_len()`.
    pub fn char_index_for_position(&self, pos: Point<Pixels>) -> Option<usize> {
        let guard = self.layout.borrow();
        let layout = guard.as_ref()?;
        let raw_byte = match layout.index_for_position(pos) {
            Ok(ix) | Err(ix) => ix,
        };
        let clamped_byte = clamp_byte(&self.text, raw_byte);
        Some(byte_to_char(&self.text, clamped_byte))
    }

    /// Native mouse-down handling: single click places caret (or Shift+Click extends),
    /// double-click selects word, triple-click selects all. Returns `true` if drag selection should start.
    pub fn handle_mouse_down(
        &mut self,
        pos: Point<Pixels>,
        click_count: usize,
        shift: bool,
    ) -> bool {
        self.marked_range = None;
        let len = self.char_len();
        if len == 0 {
            self.cursor = 0;
            self.anchor = None;
            return false;
        }
        if click_count >= 3 {
            self.select_all();
            return false;
        }
        let idx = self.char_index_for_position(pos).unwrap_or(len);
        if click_count == 2 {
            let (s, e) = word_char_bounds(&self.text, idx);
            self.anchor = if s != e { Some(s) } else { None };
            self.cursor = e;
            return false;
        }
        if shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor.min(len));
            }
            self.cursor = idx;
        } else {
            self.anchor = Some(idx);
            self.cursor = idx;
        }
        true
    }

    /// Update drag selection head as mouse moves while left button is held.
    pub fn handle_mouse_drag(&mut self, pos: Point<Pixels>) -> bool {
        let Some(idx) = self.char_index_for_position(pos) else {
            return false;
        };
        if self.anchor.is_none() {
            self.anchor = Some(self.cursor);
        }
        if self.cursor != idx {
            self.cursor = idx;
            true
        } else {
            false
        }
    }

    /// Clear zero-width anchor on mouse up so caret renders cleanly without stale anchor.
    pub fn finish_mouse_drag(&mut self) {
        if self.anchor == Some(self.cursor) {
            self.anchor = None;
        }
    }

    /// Returns true for navigation/deletion keys handled directly in `on_key_down`.
    /// Printable characters return false so GPUI forwards them to OS IME / EntityInputHandler.
    pub fn handles_key(key: &str) -> bool {
        matches!(key, "left" | "right" | "home" | "end" | "backspace" | "delete")
    }

    pub fn handles_key_for(&self, key: &str) -> bool {
        Self::handles_key(key) || (self.multiline && matches!(key, "up" | "down"))
    }

    /// Handle a keystroke. Returns `true` if the text content was modified (not just cursor move).
    pub fn handle_key(&mut self, key: &str, _key_char: Option<&str>, mods: &Modifiers) -> bool {
        let primary = is_primary(mods);
        let len = self.char_len();
        self.cursor = self.cursor.min(len);

        // Handle navigation & deletion keys only (printable characters arrive via GPUI EntityInputHandler / IME!)
        match key {
            "left" => {
                if !mods.shift {
                    if let Some(range) = self.selection_char_range() {
                        self.cursor = range.start;
                        self.anchor = None;
                        return false;
                    }
                    self.anchor = None;
                } else if self.anchor.is_none() {
                    self.anchor = Some(self.cursor);
                }

                if primary {
                    self.cursor = if self.multiline {
                        line_start_char(&self.text, self.cursor)
                    } else {
                        0
                    };
                } else if mods.alt {
                    self.cursor = prev_word_boundary(&self.text, self.cursor);
                } else {
                    self.cursor = self.cursor.saturating_sub(1);
                }
                false
            }
            "right" => {
                if !mods.shift {
                    if let Some(range) = self.selection_char_range() {
                        self.cursor = range.end;
                        self.anchor = None;
                        return false;
                    }
                    self.anchor = None;
                } else if self.anchor.is_none() {
                    self.anchor = Some(self.cursor);
                }

                if primary {
                    self.cursor = if self.multiline {
                        line_end_char(&self.text, self.cursor)
                    } else {
                        len
                    };
                } else if mods.alt {
                    self.cursor = next_word_boundary(&self.text, self.cursor);
                } else {
                    self.cursor = (self.cursor + 1).min(len);
                }
                false
            }
            "up" if self.multiline => {
                if mods.shift {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.cursor);
                    }
                } else {
                    self.anchor = None;
                }
                self.cursor = move_cursor_vertical(&self.text, self.cursor, -1);
                false
            }
            "down" if self.multiline => {
                if mods.shift {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.cursor);
                    }
                } else {
                    self.anchor = None;
                }
                self.cursor = move_cursor_vertical(&self.text, self.cursor, 1);
                false
            }
            "home" => {
                if mods.shift {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.cursor);
                    }
                } else {
                    self.anchor = None;
                }
                self.cursor = if self.multiline && !primary {
                    line_start_char(&self.text, self.cursor)
                } else {
                    0
                };
                false
            }
            "end" => {
                if mods.shift {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.cursor);
                    }
                } else {
                    self.anchor = None;
                }
                self.cursor = if self.multiline && !primary {
                    line_end_char(&self.text, self.cursor)
                } else {
                    len
                };
                false
            }
            "backspace" => {
                if self.delete_selection() {
                    return true;
                }
                if self.cursor == 0 {
                    return false;
                }
                let target = if primary {
                    if self.multiline {
                        line_start_char(&self.text, self.cursor)
                    } else {
                        0
                    }
                } else if mods.alt {
                    prev_word_boundary(&self.text, self.cursor)
                } else {
                    self.cursor - 1
                };
                let s = char_to_byte(&self.text, target);
                let e = char_to_byte(&self.text, self.cursor);
                self.text.replace_range(s..e, "");
                self.cursor = target;
                true
            }
            "delete" => {
                if self.delete_selection() {
                    return true;
                }
                if self.cursor >= len {
                    return false;
                }
                let target = if mods.alt {
                    next_word_boundary(&self.text, self.cursor)
                } else {
                    self.cursor + 1
                };
                let s = char_to_byte(&self.text, self.cursor);
                let e = char_to_byte(&self.text, target);
                self.text.replace_range(s..e, "");
                true
            }
            _ => false,
        }
    }

    /// Render the text input via GPUI `StyledText` (storing its live `TextLayout` for pixel-exact
    /// mouse click/drag selection) with a crisp vertical caret overlay and native selection tint.
    pub fn render_content(
        &self,
        placeholder: &str,
        focused: bool,
        theme: Theme,
        caret_height: Pixels,
    ) -> AnyElement {
        if self.text.is_empty() {
            *self.layout.borrow_mut() = None;
            if focused {
                return div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(!self.multiline, |d| d.whitespace_nowrap())
                    .child(
                        div()
                            .w(px(1.5))
                            .h(caret_height)
                            .mr(px(1.0))
                            .flex_shrink_0()
                            .rounded(px(1.0))
                            .bg(theme.accent_primary),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme.text_muted)
                            .child(placeholder.to_string()),
                    )
                    .into_any_element();
            } else {
                return div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(!self.multiline, |d| d.whitespace_nowrap())
                    .text_color(theme.text_muted)
                    .child(placeholder.to_string())
                    .into_any_element();
            }
        }

        // Trailing space sentinel when multiline ends with `\n` so GPUI renders the blank last line
        // and `position_for_index(self.text.len())` places the caret cleanly on it.
        let display_text = if self.multiline && self.text.ends_with('\n') {
            format!("{} ", self.text)
        } else {
            self.text.clone()
        };

        let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
        if focused {
            if let Some(ref marked) = self.marked_range {
                let s = clamp_byte(&self.text, marked.start);
                let e = clamp_byte(&self.text, marked.end).max(s);
                if s < e {
                    highlights.push((
                        s..e,
                        HighlightStyle {
                            background_color: Some(theme.accent_soft.into()),
                            underline: Some(UnderlineStyle {
                                thickness: px(1.0),
                                color: Some(theme.accent_primary.into()),
                                wavy: false,
                            }),
                            ..Default::default()
                        },
                    ));
                }
            } else if let Some(sel) = self.selection_char_range() {
                let s = char_to_byte(&self.text, sel.start);
                let e = char_to_byte(&self.text, sel.end);
                if s < e {
                    highlights.push((
                        s..e,
                        HighlightStyle {
                            background_color: Some(theme.selection_bg.into()),
                            ..Default::default()
                        },
                    ));
                }
            }
        }

        let styled = if highlights.is_empty() {
            StyledText::new(display_text)
        } else {
            StyledText::new(display_text).with_highlights(highlights)
        };
        let layout_handle = styled.layout().clone();
        *self.layout.borrow_mut() = Some(layout_handle.clone());

        let show_caret = focused && self.selection_char_range().is_none();
        let cursor_byte = if let Some(ref marked) = self.marked_range {
            clamp_byte(&self.text, marked.end)
        } else {
            char_to_byte(&self.text, self.cursor)
        };
        let caret_color = theme.accent_primary;

        div()
            .relative()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .when(!self.multiline, |d| d.whitespace_nowrap())
            .text_color(theme.text_primary)
            .child(styled)
            .when(show_caret, |d| {
                d.child(
                    canvas(
                        move |_, _, _| {},
                        move |_, _, window, _| {
                            if let Some(pt) = layout_handle.position_for_index(cursor_byte) {
                                let lh = layout_handle.line_height();
                                let ch = caret_height.min(lh);
                                let y_off = ((lh - ch) * 0.5).max(px(0.0));
                                window.paint_quad(fill(
                                    Bounds::new(point(pt.x, pt.y + y_off), size(px(1.5), ch)),
                                    caret_color,
                                ));
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .into_any_element()
    }
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn byte_to_char(s: &str, byte_idx: usize) -> usize {
    let b = clamp_byte(s, byte_idx);
    s[..b].chars().count()
}

fn clamp_byte(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_char_bounds(s: &str, char_idx: usize) -> (usize, usize) {
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() {
        return (0, 0);
    }
    let idx = char_idx.min(chars.len().saturating_sub(1));
    let target_word = is_word_char(chars[idx]);
    let mut start = idx;
    while start > 0 && is_word_char(chars[start - 1]) == target_word {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < chars.len() && is_word_char(chars[end]) == target_word {
        end += 1;
    }
    (start, end)
}

fn line_start_char(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let mut i = cursor.min(chars.len());
    while i > 0 && chars[i - 1] != '\n' {
        i -= 1;
    }
    i
}

fn line_end_char(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let mut i = cursor.min(chars.len());
    while i < chars.len() && chars[i] != '\n' {
        i += 1;
    }
    i
}

fn move_cursor_vertical(s: &str, cursor: usize, delta: isize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let cur = cursor.min(chars.len());
    let cur_line_start = line_start_char(s, cur);
    let col = cur - cur_line_start;
    if delta < 0 {
        if cur_line_start == 0 {
            return 0;
        }
        let prev_line_end = cur_line_start - 1;
        let prev_line_start = line_start_char(s, prev_line_end);
        (prev_line_start + col).min(prev_line_end)
    } else {
        let cur_line_end = line_end_char(s, cur);
        if cur_line_end >= chars.len() {
            return chars.len();
        }
        let next_line_start = cur_line_end + 1;
        let next_line_end = line_end_char(s, next_line_start);
        (next_line_start + col).min(next_line_end)
    }
}

fn prev_word_boundary(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let mut i = cursor.min(chars.len());
    while i > 0 && !is_word_char(chars[i - 1]) {
        i -= 1;
    }
    while i > 0 && is_word_char(chars[i - 1]) {
        i -= 1;
    }
    i
}

fn next_word_boundary(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let mut i = cursor.min(chars.len());
    while i < chars.len() && is_word_char(chars[i]) {
        i += 1;
    }
    while i < chars.len() && !is_word_char(chars[i]) {
        i += 1;
    }
    i
}

fn is_primary(mods: &Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        mods.platform
    }
    #[cfg(not(target_os = "macos"))]
    {
        mods.control
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn text_input_supports_cursor_arrows_word_jump_and_selection() {
        let mut inp = TextInputState::new("hello world");
        let none = Modifiers::default();
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };

        // Left arrow moves cursor back
        inp.handle_key("left", None, &none);
        assert_eq!(inp.cursor, 10);

        // Alt+Left jumps to start of "world"
        inp.handle_key("left", None, &alt);
        assert_eq!(inp.cursor, 6);

        // Insert at cursor (simulating IME commit)
        inp.ime_replace_text(None, "你好");
        assert_eq!(inp.text, "hello 你好world");
        assert_eq!(inp.cursor, 8);

        // Shift+Left selects "好", Backspace deletes it
        inp.handle_key("left", None, &shift);
        assert_eq!(inp.selected_text().as_deref(), Some("好"));
        assert!(inp.handle_key("backspace", None, &none));
        assert_eq!(inp.text, "hello 你world");

        // Forward delete removes 'w'
        assert!(inp.handle_key("delete", None, &none));
        assert_eq!(inp.text, "hello 你orld");

        // Multiline Shift+Enter + Up/Down navigation
        let mut ml = TextInputState::new_multiline("first");
        ml.insert_newline();
        ml.insert_str("second");
        assert_eq!(ml.text, "first\nsecond");
        ml.handle_key("up", None, &none);
        assert_eq!(ml.cursor, 5); // end of "first"
        ml.handle_key("down", None, &none);
        assert_eq!(ml.cursor, 11); // col 5 of "second"
    }
}
