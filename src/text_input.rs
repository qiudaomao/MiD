use crate::theme::Theme;
use gpui::*;
use std::ops::Range;

/// Native-feeling single-line text input state supporting arrow-key cursor movement,
/// Shift selection, Alt/Option word navigation, Cmd+Left/Right/Home/End, Cmd+A/C/X/V,
/// Backspace, forward Delete, Alt+Backspace word delete, Cmd+Backspace line delete,
/// AND full macOS/Windows CJK IME marked/composing text!
#[derive(Clone, Debug, Default)]
pub struct TextInputState {
    pub text: String,
    /// Cursor position as a character index (`0..=self.char_len()`).
    pub cursor: usize,
    /// Optional selection anchor as a character index.
    pub anchor: Option<usize>,
    /// Active IME marked/composing range as UTF-8 byte range within `self.text`.
    pub marked_range: Option<Range<usize>>,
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
        }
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
    pub fn set_text_with_selection(&mut self, value: impl Into<String>, start_char: usize, end_char: usize) {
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

    /// Replace a UTF-8 byte range (or current marked/selected range when `None`) with committed text.
    pub fn ime_replace_text(&mut self, range_utf8: Option<Range<usize>>, new_text: &str) {
        let range = range_utf8
            .or_else(|| self.marked_range.take())
            .unwrap_or_else(|| self.selection_byte_range());
        let s = clamp_byte(&self.text, range.start);
        let e = clamp_byte(&self.text, range.end).max(s);
        let clean = new_text.replace(['\r', '\n'], " ");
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
        let clean = new_text.replace(['\r', '\n'], " ");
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
        self.delete_selection();
        let byte_idx = char_to_byte(&self.text, self.cursor);
        self.text.insert_str(byte_idx, s);
        self.cursor += s.chars().count();
        self.anchor = None;
    }

    /// Returns true for navigation/deletion keys handled directly in `on_key_down`.
    /// Printable characters return false so GPUI forwards them to OS IME / EntityInputHandler.
    pub fn handles_key(key: &str) -> bool {
        matches!(key, "left" | "right" | "home" | "end" | "backspace" | "delete")
    }

    /// Handle a keystroke. Returns `true` if the text content was modified (not just cursor move).
    pub fn handle_key(
        &mut self,
        key: &str,
        _key_char: Option<&str>,
        mods: &Modifiers,
    ) -> bool {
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
                    self.cursor = 0;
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
                    self.cursor = len;
                } else if mods.alt {
                    self.cursor = next_word_boundary(&self.text, self.cursor);
                } else {
                    self.cursor = (self.cursor + 1).min(len);
                }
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
                self.cursor = 0;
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
                self.cursor = len;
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
                    0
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

    /// Render the single-line text input with a crisp vertical caret and native blue selection highlight.
    pub fn render_content(
        &self,
        placeholder: &str,
        focused: bool,
        theme: Theme,
        caret_height: Pixels,
    ) -> AnyElement {
        if self.text.is_empty() {
            if focused {
                return div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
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
                    .whitespace_nowrap()
                    .text_color(theme.text_muted)
                    .child(placeholder.to_string())
                    .into_any_element();
            }
        }

        if !focused {
            return div()
                .flex_1()
                .min_w_0()
                .truncate()
                .whitespace_nowrap()
                .text_color(theme.text_primary)
                .child(self.text.clone())
                .into_any_element();
        }

        if let Some(ref marked) = self.marked_range {
            let s = clamp_byte(&self.text, marked.start);
            let e = clamp_byte(&self.text, marked.end).max(s);
            let before = self.text[..s].to_string();
            let composing = self.text[s..e].to_string();
            let after = self.text[e..].to_string();
            return div()
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(div().text_color(theme.text_primary).child(before))
                .child(
                    div()
                        .underline()
                        .bg(theme.accent_soft)
                        .text_color(theme.text_primary)
                        .child(composing),
                )
                .child(
                    div()
                        .w(px(1.5))
                        .h(caret_height)
                        .flex_shrink_0()
                        .rounded(px(1.0))
                        .bg(theme.accent_primary),
                )
                .child(div().text_color(theme.text_primary).child(after))
                .into_any_element();
        }

        if let Some(sel) = self.selection_char_range() {
            let s = char_to_byte(&self.text, sel.start);
            let e = char_to_byte(&self.text, sel.end);
            let before = self.text[..s].to_string();
            let mid = self.text[s..e].to_string();
            let after = self.text[e..].to_string();

            return div()
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(div().text_color(theme.text_primary).child(before))
                .child(
                    div()
                        .rounded(px(2.0))
                        .bg(theme.selection_bg)
                        .text_color(theme.text_primary)
                        .child(mid),
                )
                .child(div().text_color(theme.text_primary).child(after))
                .into_any_element();
        }

        let b = char_to_byte(&self.text, self.cursor);
        let before = self.text[..b].to_string();
        let after = self.text[b..].to_string();

        div()
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .child(div().text_color(theme.text_primary).child(before))
            .child(
                div()
                    .w(px(1.5))
                    .h(caret_height)
                    .flex_shrink_0()
                    .rounded(px(1.0))
                    .bg(theme.accent_primary),
            )
            .child(div().text_color(theme.text_primary).child(after))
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
        let alt = Modifiers { alt: true, ..Default::default() };
        let shift = Modifiers { shift: true, ..Default::default() };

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
    }
}
