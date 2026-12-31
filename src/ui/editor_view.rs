use crate::icons::{Icon, icon};
use crate::parser::{
    InlineTokenKind, LineSyntaxKind, MarkdownTableBlock, MdBlock, MdInline, ParsedFrontmatter,
    YamlDisplayValue, extract_line_image_ref, find_table_blocks, parse_inline_syntax_spans,
    pretty_math_text, toggle_checkbox_at,
};
use crate::theme::Theme;
use crate::ui::{
    EditorMode, InputFocus, MiDWorkspace, PreviewPos, PreviewSelection, RICH_EDITOR_MAX_LINES,
    clamp_char_boundary, track_ime_bounds, word_bounds_at,
};
use crate::vault::NoteKind;
use crate::vim::{VimBuffer, VimMode};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

const MAX_PREVIEW_BLOCKS: usize = 400;
const PREVIEW_BLOCK_STRIDE: usize = 65_536;

impl MiDWorkspace {
    pub fn render_editor_workspace(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;

        let Some(active_idx) = self.active_tab else {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .rounded_t(px(11.0))
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .bg(t.bg_canvas)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(12.0))
                        .bg(t.accent_soft)
                        .child(icon(Icon::Notes, px(22.0), t.accent_primary)),
                )
                .child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child(if self.vault_loading {
                            self.tr("editor.loading_vault")
                        } else {
                            self.tr("editor.no_note")
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child(self.tr("editor.empty_hint")),
                )
                .when(!self.vault_loading, |el| {
                    el.child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .child(
                                div()
                                    .id("empty-new-md")
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .px(px(12.0))
                                    .py(px(6.5))
                                    .rounded(px(7.0))
                                    .bg(t.accent_primary)
                                    .text_color(rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.create_and_rename_note(cx);
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Plus, px(13.0), rgb(0xffffff)))
                                    .child(self.tr("editor.new_note")),
                            )
                            .child(
                                div()
                                    .id("empty-open-pal")
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .px(px(12.0))
                                    .py(px(6.5))
                                    .rounded(px(7.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .text_color(t.text_primary)
                                    .text_xs()
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_palette();
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Search, px(13.0), t.text_muted))
                                    .child(self.tr("editor.goto_anywhere")),
                            ),
                    )
                })
                .into_any_element();
        };

        let tab = &self.tabs[active_idx];
        let active_rel = tab.rel_path.clone();
        let note_kind = tab.kind;
        let frontmatter = tab.cached_frontmatter.as_ref();
        let blocks = &tab.cached_blocks;
        let raw_text = &tab.cached_raw;
        let image_paths = &tab.cached_image_paths;

        let effective_mode = if note_kind == NoteKind::PlainText {
            EditorMode::Edit
        } else {
            self.editor_mode
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .rounded_t(px(11.0))
            .bg(t.bg_canvas)
            .child(self.render_note_header_bar(&active_rel, note_kind, frontmatter.is_some(), cx))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(effective_mode == EditorMode::Edit, |el| {
                        el.child(self.render_editor_pane(
                            active_idx,
                            frontmatter,
                            false,
                            note_kind == NoteKind::Markdown,
                            cx,
                        ))
                    })
                    .when(effective_mode == EditorMode::View, |el| {
                        el.child(self.render_preview_pane(
                            active_idx,
                            note_kind,
                            frontmatter,
                            blocks,
                            raw_text,
                            image_paths,
                            true,
                            cx,
                        ))
                    })
                    .when(self.slash_open, |el| {
                        el.child(self.render_slash_menu(cx))
                    }),
            )
            .into_any_element()
    }

    /// Clean single header bar inside the lifted note card (tabs live in the top macOS titlebar!).
    fn render_note_header_bar(
        &self,
        rel_path: &str,
        kind: NoteKind,
        has_yaml: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let segments: Vec<&str> = rel_path.split('/').collect();
        let is_bookmarked = self.vault.bookmarks.contains(rel_path);
        let is_pinned = self.vault.pins.contains(rel_path);
        let rel_bm = rel_path.to_string();
        let rel_pin = rel_path.to_string();
        let is_dirty = self.active_tab_ref().is_some_and(|tab| tab.buffer.dirty);

        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .gap(px(8.0))
            .h(px(36.0))
            .px(px(16.0))
            .rounded_t(px(11.0))
            .bg(t.bg_canvas)
            .border_b_1()
            .border_color(t.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .children(segments.iter().enumerate().map(|(idx, seg)| {
                        let is_last = idx + 1 == segments.len();
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .when(idx > 0, |d| {
                                d.child(icon(Icon::ChevronRight, px(11.0), t.text_muted))
                            })
                            .child(
                                div()
                                    .text_xs()
                                    .whitespace_nowrap()
                                    .text_color(if is_last {
                                        t.text_primary
                                    } else {
                                        t.text_muted
                                    })
                                    .when(is_last, |d| d.font_weight(FontWeight::MEDIUM))
                                    .child((*seg).to_string()),
                            )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(6.0))
                    .when(kind == NoteKind::Markdown, |el| {
                        let expanded = !self.yaml_collapsed && (has_yaml || self.prop_adding);
                        el.child(
                            div()
                                .id("bc-toggle-yaml")
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .px(px(6.0))
                                .py(px(2.5))
                                .rounded(px(5.0))
                                .hover(|s| s.bg(t.bg_hover))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(if expanded {
                                    t.accent_primary
                                } else {
                                    t.text_muted
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if expanded {
                                        this.yaml_collapsed = true;
                                        this.cancel_property_edit();
                                    } else {
                                        this.yaml_collapsed = false;
                                        if !has_yaml {
                                            this.start_add_property();
                                        }
                                    }
                                    cx.notify();
                                }))
                                .child(icon(
                                    if !expanded {
                                        Icon::ChevronRight
                                    } else {
                                        Icon::ChevronDown
                                    },
                                    px(11.0),
                                    if expanded {
                                        t.accent_primary
                                    } else {
                                        t.text_muted
                                    },
                                ))
                                .child(self.tr("editor.properties")),
                        )
                    })
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(t.bg_elevated)
                            .text_size(px(10.0))
                            .text_color(t.text_muted)
                            .child(self.kind_label(kind)),
                    )
                    .child(
                        div()
                            .id("tab-pin-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .when(is_pinned, |el| el.bg(t.accent_soft))
                            .hover(|s| s.bg(t.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_pin_note(&rel_pin, cx);
                                cx.notify();
                            }))
                            .child(icon(
                                Icon::Pin,
                                px(12.5),
                                if is_pinned {
                                    t.accent_primary
                                } else {
                                    t.text_muted
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("tab-bookmark-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .hover(|s| s.bg(t.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let added = this.vault.toggle_bookmark(&rel_bm);
                                this.notify_toast(
                                    if added {
                                        format!("Bookmarked {}", rel_bm)
                                    } else {
                                        format!("Removed bookmark {}", rel_bm)
                                    },
                                    cx,
                                );
                                cx.notify();
                            }))
                            .child(icon(
                                if is_bookmarked {
                                    Icon::StarFilled
                                } else {
                                    Icon::Star
                                },
                                px(13.0),
                                if is_bookmarked {
                                    t.tag_important
                                } else {
                                    t.text_muted
                                },
                            )),
                    )
                    .child(
                        div()
                            .id("paste-img-btn")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(7.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.text_muted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.paste_image_explicit(cx);
                                cx.notify();
                            }))
                            .child(icon(Icon::Image, px(12.5), t.text_muted))
                            .child(self.tr("editor.paste")),
                    )
                    .child(
                        // Subtle auto-save status indicator (Cmd+S saves & syncs!)
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(7.0))
                            .py(px(2.5))
                            .rounded(px(5.0))
                            .bg(t.bg_elevated)
                            .text_size(px(10.5))
                            .text_color(if is_dirty {
                                t.tag_important
                            } else {
                                t.text_muted
                            })
                            .child(
                                div()
                                    .w(px(5.0))
                                    .h(px(5.0))
                                    .rounded_full()
                                    .bg(if is_dirty {
                                        t.tag_important
                                    } else {
                                        t.success
                                    }),
                            )
                            .child(if is_dirty {
                                self.tr("editor.modified")
                            } else {
                                self.tr("editor.autosaved")
                            }),
                    ),
            )
    }

    fn render_editor_pane(
        &self,
        tab_idx: usize,
        frontmatter: Option<&ParsedFrontmatter>,
        has_right_border: bool,
        is_merged: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let tab = &self.tabs[tab_idx];
        let total_lines = tab.buffer.lines.len();
        let is_md = tab.kind == NoteKind::Markdown;
        let use_wrapping_editor = total_lines <= RICH_EDITOR_MAX_LINES;
        let scroll_handle = tab.scroll_handle.clone();
        let rich_scroll_handle = tab.editor_scroll_handle.clone();
        let is_dual = has_right_border;

        let editor_body: AnyElement = if use_wrapping_editor {
            let is_focused = self.input_focus == InputFocus::Editor;
            let buf = &tab.buffer;
            let cursor_color = match buf.mode {
                VimMode::Normal => t.vim_normal,
                VimMode::Insert => t.vim_insert,
                VimMode::Visual => t.vim_visual,
                VimMode::Command => t.vim_command,
            };

            // Detect GFM tables for visual interactive editing (Markdown only)
            let tables = if is_md {
                find_table_blocks(&buf.lines)
            } else {
                Vec::new()
            };
            let mut row_items: Vec<AnyElement> = Vec::with_capacity(total_lines);
            let mut r = 0usize;
            while r < total_lines {
                // Hide raw YAML frontmatter lines while Property Editor card is open (Markdown only)
                let syn = tab
                    .cached_line_syntax
                    .get(r)
                    .copied()
                    .unwrap_or(LineSyntaxKind::Normal);
                if is_md
                    && !self.yaml_collapsed
                    && matches!(
                        syn,
                        LineSyntaxKind::FrontmatterFence | LineSyntaxKind::FrontmatterKey
                    )
                    && r != buf.row
                {
                    r += 1;
                    continue;
                }

                // Render Markdown tables using our visual interactive Table Editor
                if is_md {
                    if let Some(tbl) = tables.iter().find(|tb| tb.start_row == r) {
                        let editing_this_table = self
                            .table_edit_cell
                            .is_some_and(|(s, _, _)| s == tbl.start_row);
                        let cursor_inside_raw = !is_merged
                            && !editing_this_table
                            && buf.row >= tbl.start_row
                            && buf.row <= tbl.end_row;
                        if !cursor_inside_raw {
                            row_items.push(self.render_visual_table_editor(tab_idx, tbl, cx));
                            r = tbl.end_row + 1;
                            continue;
                        }
                    }
                }

                // In Merged Live mode, group multi-line `$$ ... $$` math blocks when cursor is outside
                if is_md && is_merged && buf.lines[r].trim() == "$$" {
                    if let Some(close_r) = ((r + 1)..total_lines)
                        .find(|&j| buf.lines[j].trim() == "$$")
                    {
                        if buf.row < r || buf.row > close_r {
                            let tex = buf.lines[r + 1..close_r].join("\n");
                            let jump_r = r + 1;
                            row_items.push(
                                div()
                                    .id(SharedString::from(format!("merged-math-{}", r)))
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .w_full()
                                    .my(px(4.0))
                                    .px(px(16.0))
                                    .py(px(12.0))
                                    .rounded(px(9.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .hover(|s| s.border_color(t.accent_primary))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.focus_handle.focus(window);
                                        this.input_focus = InputFocus::Editor;
                                        if let Some(tab) = this.tabs.get_mut(tab_idx) {
                                            tab.buffer.set_cursor(jump_r, 0);
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .font_family("monospace")
                                            .text_base()
                                            .text_color(t.accent_primary)
                                            .child(pretty_math_text(&tex)),
                                    )
                                    .into_any_element(),
                            );
                            r = close_r + 1;
                            continue;
                        }
                    }
                }

                // Group each fenced code block (opening ``` .. closing ```) into one seamless code container
                if is_md
                    && matches!(
                        syn,
                        LineSyntaxKind::CodeFence | LineSyntaxKind::CodeBody
                    )
                {
                    let start_r = r;
                    let mut code_rows: Vec<AnyElement> = Vec::new();
                    code_rows.push(self.render_rich_editor_line(
                        tab_idx,
                        r,
                        is_md,
                        is_focused,
                        is_merged && is_md,
                        cursor_color,
                        cx,
                    ));
                    r += 1;
                    while r < total_lines {
                        let s = tab
                            .cached_line_syntax
                            .get(r)
                            .copied()
                            .unwrap_or(LineSyntaxKind::Normal);
                        if !matches!(s, LineSyntaxKind::CodeFence | LineSyntaxKind::CodeBody) {
                            break;
                        }
                        code_rows.push(self.render_rich_editor_line(
                            tab_idx,
                            r,
                            is_md,
                            is_focused,
                            is_merged && is_md,
                            cursor_color,
                            cx,
                        ));
                        r += 1;
                        if s == LineSyntaxKind::CodeFence {
                            break;
                        }
                    }
                    row_items.push(
                        div()
                            .id(SharedString::from(format!("merged-code-{}", start_r)))
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w_0()
                            .my(px(4.0))
                            .py(px(6.0))
                            .px(px(4.0))
                            .rounded(px(8.0))
                            .bg(t.bg_code)
                            .border_1()
                            .border_color(t.border_subtle)
                            .children(code_rows)
                            .into_any_element(),
                    );
                    continue;
                }

                row_items.push(self.render_rich_editor_line(
                    tab_idx,
                    r,
                    is_md,
                    is_focused,
                    is_merged && is_md,
                    cursor_color,
                    cx,
                ));
                r += 1;
            }

            div()
                .id("editor-rich-scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .track_scroll(&rich_scroll_handle)
                .on_scroll_wheel(cx.listener(move |this, _, _, cx| {
                    if is_dual {
                        if let Some(cur) = this.tabs.get(tab_idx) {
                            cur.sync_preview_from_editor_scroll();
                        }
                        cx.notify();
                    }
                }))
                .px(px(if is_dual || !is_md { 18.0 } else { 36.0 }))
                .py(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .min_w_0()
                        .when(!is_dual && is_md, |el| el.max_w(px(820.0)).mx_auto())
                        .gap(px(if is_merged && is_md { 4.0 } else { 2.0 }))
                        .children(row_items),
                )
                .into_any_element()
        } else {
            // Virtualized O(visible_lines) fallback for plain-text or gigantic (>800 line) files
            uniform_list(
                "editor-lines-list",
                total_lines,
                cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                    let t = this.theme;
                    let is_focused = this.input_focus == InputFocus::Editor;
                    let Some(tab) = this.tabs.get(tab_idx) else {
                        return Vec::new();
                    };
                    let buf = &tab.buffer;
                    let is_md = tab.kind == NoteKind::Markdown;
                    let cursor_color = match buf.mode {
                        VimMode::Normal => t.vim_normal,
                        VimMode::Insert => t.vim_insert,
                        VimMode::Visual => t.vim_visual,
                        VimMode::Command => t.vim_command,
                    };

                    let mut rows = Vec::with_capacity(range.len());
                    for row_idx in range {
                        let Some(line) = buf.lines.get(row_idx) else {
                            continue;
                        };
                        let syntax = tab
                            .cached_line_syntax
                            .get(row_idx)
                            .copied()
                            .unwrap_or(LineSyntaxKind::Normal);
                        let is_cur = row_idx == buf.row;
                        let is_vis = buf.is_line_visually_selected(row_idx);

                        let base_text_color = match syntax {
                            LineSyntaxKind::Heading(_) => t.syntax_heading,
                            LineSyntaxKind::CodeFence | LineSyntaxKind::CodeBody => t.syntax_code,
                            LineSyntaxKind::MathBlock => t.accent_primary,
                            LineSyntaxKind::FrontmatterFence => t.text_muted,
                            LineSyntaxKind::FrontmatterKey => t.syntax_meta,
                            LineSyntaxKind::BlockQuote => t.syntax_quote,
                            LineSyntaxKind::CheckboxDone => t.success,
                            LineSyntaxKind::CheckboxOpen | LineSyntaxKind::ListItem => {
                                t.text_primary
                            }
                            LineSyntaxKind::ImageEmbed => t.syntax_link,
                            LineSyntaxKind::Rule => t.text_muted,
                            LineSyntaxKind::Normal => t.text_secondary,
                        };
                        let is_heading = matches!(syntax, LineSyntaxKind::Heading(_));
                        let is_code = matches!(
                            syntax,
                            LineSyntaxKind::CodeFence | LineSyntaxKind::CodeBody
                        );

                        let line_content: AnyElement = if is_cur && is_focused {
                            let anchor = this.ime_anchor_bounds.clone();
                            render_active_line_with_inline_styles(
                                line,
                                syntax,
                                is_md,
                                buf,
                                cursor_color,
                                t,
                                px(16.0),
                                anchor,
                                None,
                            )
                        } else {
                            let hl = build_editor_inline_highlights(line, syntax, is_md, t);
                            let display = if line.is_empty() {
                                " ".to_string()
                            } else {
                                line.clone()
                            };
                            let styled = if hl.is_empty() {
                                StyledText::new(display)
                            } else {
                                StyledText::new(display).with_highlights(hl)
                            };
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .text_color(base_text_color)
                                .when(is_heading, |d| d.font_weight(FontWeight::BOLD))
                                .when(syntax == LineSyntaxKind::BlockQuote, |d| d.italic())
                                .child(styled)
                                .into_any_element()
                        };

                        rows.push(
                            div()
                                .id(SharedString::from(format!("ed-line-{}", row_idx)))
                                .relative()
                                .flex()
                                .items_center()
                                .h(px(22.0))
                                .w_full()
                                .px(px(12.0))
                                .font_family("monospace")
                                .text_sm()
                                .when(is_vis, |el| el.bg(t.soft_bg(t.vim_visual)))
                                .when(is_cur && !is_vis, |el| {
                                    el.bg(t.bg_elevated).child(
                                        div()
                                            .absolute()
                                            .left(px(0.0))
                                            .top(px(2.0))
                                            .bottom(px(2.0))
                                            .w(px(2.5))
                                            .bg(cursor_color),
                                    )
                                })
                                .when(!is_cur && !is_vis && is_code, |el| el.bg(t.bg_code))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.input_focus = InputFocus::Editor;
                                    if let Some(tab) = this.active_tab_mut() {
                                        let end_col = tab
                                            .buffer
                                            .lines
                                            .get(row_idx)
                                            .map(|l| l.chars().count())
                                            .unwrap_or(0);
                                        tab.buffer.set_cursor(row_idx, end_col);
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .w(px(44.0))
                                        .pr(px(12.0))
                                        .mr(px(8.0))
                                        .border_r_1()
                                        .border_color(t.border_subtle)
                                        .text_xs()
                                        .text_color(if is_cur {
                                            t.accent_primary
                                        } else {
                                            t.text_muted
                                        })
                                        .child(format!("{:>4}", row_idx + 1)),
                                )
                                .child(line_content),
                        );
                    }
                    rows
                }),
            )
            .track_scroll(scroll_handle)
            .on_scroll_wheel(cx.listener(move |this, _, _, cx| {
                if is_dual {
                    if let Some(cur) = this.tabs.get(tab_idx) {
                        cur.sync_preview_from_editor_scroll();
                    }
                    cx.notify();
                }
            }))
            .flex_1()
            .size_full()
            .py(px(8.0))
            .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .bg(t.bg_canvas)
            .when(has_right_border, |el| {
                el.border_r_1().border_color(t.border_subtle)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.input_focus = InputFocus::Editor;
                    if let Some(tab) = this.active_tab_mut() {
                        tab.preview_selection = None;
                    }
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.input_focus = InputFocus::Editor;
                    this.show_editor_context_menu(event.position, window, cx);
                }),
            )
            .when(
                is_md && !self.yaml_collapsed && (frontmatter.is_some() || self.prop_adding),
                |inner| {
                    inner.child(
                        div()
                            .px(px(16.0))
                            .pt(px(12.0))
                            .pb(px(6.0))
                            .child(self.render_yaml_card(frontmatter, cx)),
                    )
                },
            )
            .child(editor_body)
    }

    /// Interactive Visual Table Editor: click any header or cell to edit with CJK IME,
    /// press Tab/Enter to move/commit, and click `+ Row` / `+ Col` or delete icons — writes
    /// clean aligned Markdown pipe tables back to the buffer automatically!
    fn render_visual_table_editor(
        &self,
        _tab_idx: usize,
        table: &MarkdownTableBlock,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let start_row = table.start_row;
        let end_row = table.end_row;
        let col_count = table.headers.len().max(1);
        let cell_focused = self.input_focus == InputFocus::TableCell;

        div()
            .id(SharedString::from(format!("vtbl-{}", start_row)))
            .flex()
            .flex_col()
            .w_full()
            .my(px(6.0))
            .rounded(px(9.0))
            .bg(t.bg_canvas)
            .border_1()
            .border_color(t.border_strong)
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }),
            )
            // Compact toolbar
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(5.0))
                    .bg(t.bg_elevated)
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(icon(Icon::Table, px(12.5), t.accent_primary))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_muted)
                                    .child(format!(
                                        "{} × {}",
                                        table.rows.len() + 1,
                                        col_count
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .id(SharedString::from(format!("vtbl-add-row-{}", start_row)))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(t.accent_soft)
                                    .hover(|s| s.bg(t.bg_selected))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.accent_primary)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.add_table_row(start_row, end_row, cx);
                                        cx.notify();
                                    }))
                                    .child(self.tr("editor.add_row")),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("vtbl-add-col-{}", start_row)))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .bg(t.accent_soft)
                                    .hover(|s| s.bg(t.bg_selected))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.accent_primary)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.add_table_col(start_row, end_row, cx);
                                        cx.notify();
                                    }))
                                    .child(self.tr("editor.add_col")),
                            ),
                    ),
            )
            // Header row (row_in_table = 0)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .bg(t.bg_elevated)
                    .border_b_1()
                    .border_color(t.border_strong)
                    .children((0..col_count).map(|ci| {
                        let text = table.headers.get(ci).cloned().unwrap_or_default();
                        let is_editing = self.table_edit_cell == Some((start_row, 0, ci));
                        div()
                            .id(SharedString::from(format!("vtbl-h-{}-{}", start_row, ci)))
                            .relative()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_1()
                            .min_w_0()
                            .px(px(9.0))
                            .py(px(6.0))
                            .when(ci > 0, |d| d.border_l_1().border_color(t.border_subtle))
                            .when(is_editing, |d| {
                                d.bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.accent_primary)
                                    .when(cell_focused, |dd| {
                                        dd.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                    })
                            })
                            .when(!is_editing, |d| {
                                d.hover(|s| s.bg(t.bg_hover)).cursor_text()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.focus_handle.focus(window);
                                    if this.table_edit_cell == Some((start_row, 0, ci)) {
                                        this.input_focus = InputFocus::TableCell;
                                        if this.table_cell_input.handle_mouse_down(
                                            event.position,
                                            event.click_count,
                                            event.modifiers.shift,
                                        ) {
                                            this.text_input_dragging = Some(InputFocus::TableCell);
                                        } else {
                                            this.text_input_dragging = None;
                                        }
                                    } else {
                                        this.start_edit_table_cell(start_row, 0, ci, cx);
                                        if event.click_count >= 2 {
                                            this.table_cell_input.select_all();
                                        }
                                        this.text_input_dragging = None;
                                    }
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.focus_handle.focus(window);
                                    if this.table_edit_cell != Some((start_row, 0, ci)) {
                                        this.start_edit_table_cell(start_row, 0, ci, cx);
                                        this.table_cell_input.select_all();
                                    }
                                    this.show_text_input_context_menu(
                                        InputFocus::TableCell,
                                        event.position,
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .child(if is_editing {
                                self.table_cell_input
                                    .render_content("Header", cell_focused, t, px(13.0))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(if text.is_empty() { " ".to_string() } else { text })
                                    .into_any_element()
                            })
                            .when(!is_editing && col_count > 1, |d| {
                                d.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "vtbl-del-col-{}-{}",
                                            start_row, ci
                                        )))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .w(px(15.0))
                                        .h(px(15.0))
                                        .rounded(px(3.0))
                                        .hover(|s| s.bg(t.bg_hover))
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.delete_table_col(start_row, end_row, ci, cx);
                                            cx.notify();
                                        }))
                                        .child(icon(Icon::Close, px(9.5), t.text_muted)),
                                )
                            })
                    }))
                    .child(div().w(px(24.0)).flex_shrink_0()),
            )
            // Body rows (row_in_table = 1..=rows.len())
            .children(table.rows.iter().enumerate().map(|(ri, row)| {
                let row_in_table = ri + 1;
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .when(ri % 2 == 1, |d| d.bg(t.bg_sidebar))
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .children((0..col_count).map(|ci| {
                        let text = row.get(ci).cloned().unwrap_or_default();
                        let is_editing =
                            self.table_edit_cell == Some((start_row, row_in_table, ci));
                        div()
                            .id(SharedString::from(format!(
                                "vtbl-c-{}-{}-{}",
                                start_row, ri, ci
                            )))
                            .relative()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .px(px(9.0))
                            .py(px(6.0))
                            .when(ci > 0, |d| d.border_l_1().border_color(t.border_subtle))
                            .when(is_editing, |d| {
                                d.bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.accent_primary)
                                    .when(cell_focused, |dd| {
                                        dd.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                    })
                            })
                            .when(!is_editing, |d| {
                                d.hover(|s| s.bg(t.bg_hover)).cursor_text()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.focus_handle.focus(window);
                                    if this.table_edit_cell == Some((start_row, row_in_table, ci)) {
                                        this.input_focus = InputFocus::TableCell;
                                        if this.table_cell_input.handle_mouse_down(
                                            event.position,
                                            event.click_count,
                                            event.modifiers.shift,
                                        ) {
                                            this.text_input_dragging = Some(InputFocus::TableCell);
                                        } else {
                                            this.text_input_dragging = None;
                                        }
                                    } else {
                                        this.start_edit_table_cell(start_row, row_in_table, ci, cx);
                                        if event.click_count >= 2 {
                                            this.table_cell_input.select_all();
                                        }
                                        this.text_input_dragging = None;
                                    }
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.focus_handle.focus(window);
                                    if this.table_edit_cell != Some((start_row, row_in_table, ci)) {
                                        this.start_edit_table_cell(start_row, row_in_table, ci, cx);
                                        this.table_cell_input.select_all();
                                    }
                                    this.show_text_input_context_menu(
                                        InputFocus::TableCell,
                                        event.position,
                                        window,
                                        cx,
                                    );
                                }),
                            )
                            .child(if is_editing {
                                self.table_cell_input
                                    .render_content("...", cell_focused, t, px(13.0))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(if text.is_empty() { " ".to_string() } else { text })
                                    .into_any_element()
                            })
                    }))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "vtbl-del-row-{}-{}",
                                start_row, ri
                            )))
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(24.0))
                            .flex_shrink_0()
                            .hover(|s| s.bg(t.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.delete_table_row(start_row, end_row, ri, cx);
                                cx.notify();
                            }))
                            .child(icon(Icon::Close, px(10.0), t.text_muted)),
                    )
            }))
            .into_any_element()
    }

    /// Floating Slash (`/`) Quick-Insert Command Menu inside the editor.
    fn render_slash_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let items = self.filtered_slash_commands();

        div()
            .id("slash-command-popup")
            .absolute()
            .left(px(40.0))
            .bottom(px(16.0))
            .w(px(292.0))
            .max_h(px(310.0))
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .bg(t.bg_canvas)
            .border_1()
            .border_color(t.border_strong)
            .shadow_lg()
            .occlude()
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded_t(px(9.0))
                    .bg(t.bg_elevated)
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.accent_primary)
                            .child(if self.slash_query.is_empty() {
                                "/ Insert Block".to_string()
                            } else {
                                format!("/{}", self.slash_query)
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(t.text_muted)
                            .child("↑↓ ↵ Esc"),
                    ),
            )
            .child(
                div()
                    .id("slash-items-scroll")
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .p(px(4.0))
                    .gap(px(2.0))
                    .children(items.into_iter().enumerate().map(|(idx, cmd)| {
                        let active = idx == self.slash_selected;
                        let cmd_id = cmd.id;
                        div()
                            .id(SharedString::from(format!("slash-cmd-{}", cmd.id)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .when(active, |el| el.bg(t.accent_soft))
                            .when(!active, |el| el.hover(|s| s.bg(t.bg_hover)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.apply_slash_command(cmd_id, cx);
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .w(px(22.0))
                                            .h(px(20.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(4.0))
                                            .bg(t.bg_elevated)
                                            .font_family("monospace")
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.accent_primary)
                                            .child(cmd.badge),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.text_primary)
                                            .child(cmd.label),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family("monospace")
                                    .text_size(px(10.0))
                                    .text_color(t.text_muted)
                                    .child(cmd.hint),
                            )
                    })),
            )
    }

    /// Render a single line of the Rich / Merged Live-Styled Markdown Editor:
    /// - In `Merged` mode: non-cursor lines render preview-formatted typography (headings without `#`,
    ///   rendered inline math `$xx$`, clickable checkboxes, clean quotes/lists) and reveal raw editable
    ///   syntax immediately when clicked!
    /// - In `Edit`/`Dual` mode: live inline syntax highlighting with exact click-to-cursor placement and CJK IME!
    fn render_rich_editor_line(
        &self,
        tab_idx: usize,
        row_idx: usize,
        is_md: bool,
        is_focused: bool,
        is_merged: bool,
        cursor_color: Rgba,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let tab = &self.tabs[tab_idx];
        let buf = &tab.buffer;
        let line = buf
            .lines
            .get(row_idx)
            .map(|s| s.as_str())
            .unwrap_or("");
        let syntax = if is_md {
            tab.cached_line_syntax
                .get(row_idx)
                .copied()
                .unwrap_or(LineSyntaxKind::Normal)
        } else {
            LineSyntaxKind::Normal
        };
        let is_cur = row_idx == buf.row;
        let is_vis = buf.is_line_visually_selected(row_idx);

        let is_code =
            is_md && matches!(syntax, LineSyntaxKind::CodeFence | LineSyntaxKind::CodeBody);
        let is_math = is_md && syntax == LineSyntaxKind::MathBlock;
        let is_fm = is_md
            && matches!(
                syntax,
                LineSyntaxKind::FrontmatterFence | LineSyntaxKind::FrontmatterKey
            );
        let is_quote = is_md && syntax == LineSyntaxKind::BlockQuote;
        let is_rule = is_md && syntax == LineSyntaxKind::Rule;

        let caret_height = if is_md {
            match syntax {
                LineSyntaxKind::Heading(1) => px(24.0),
                LineSyntaxKind::Heading(2) => px(20.0),
                LineSyntaxKind::Heading(3) => px(18.0),
                _ => px(16.0),
            }
        } else {
            px(16.0)
        };

        let base_color = if !is_md {
            t.text_primary
        } else {
            match syntax {
                LineSyntaxKind::Heading(_) => t.text_primary,
                LineSyntaxKind::CodeFence | LineSyntaxKind::CodeBody => t.syntax_code,
                LineSyntaxKind::MathBlock => t.accent_primary,
                LineSyntaxKind::FrontmatterFence => t.text_muted,
                LineSyntaxKind::FrontmatterKey => t.syntax_meta,
                LineSyntaxKind::BlockQuote => t.syntax_quote,
                LineSyntaxKind::CheckboxDone => t.text_muted,
                LineSyntaxKind::Rule => t.text_muted,
                _ => t.text_primary,
            }
        };

        // Check for inline image preview on image embed lines
        let inline_img_path = if is_md && syntax == LineSyntaxKind::ImageEmbed {
            extract_line_image_ref(line).and_then(|ref_str| {
                tab.cached_image_paths
                    .get(&ref_str)
                    .cloned()
                    .flatten()
                    .or_else(|| self.vault.resolve_image_path(Some(&tab.rel_path), &ref_str))
            })
        } else {
            None
        };

        // Render text content (all soft-wrapping!):
        // 1) Active cursor line with caret/Vim block cursor/IME & click-to-place cursor
        // 2) Horizontal rule
        // 3) In Merged Live mode: clean rendered preview line
        // 4) In Edit/Dual/Plaintext mode: soft-wrapping StyledText with exact click-to-cursor placement
        let line_el: AnyElement = if is_cur && is_focused {
            render_active_line_with_inline_styles(
                line,
                syntax,
                is_md,
                buf,
                cursor_color,
                t,
                caret_height,
                self.ime_anchor_bounds.clone(),
                Some((tab_idx, row_idx, cx)),
            )
        } else if is_rule && !is_cur {
            div()
                .flex()
                .items_center()
                .w_full()
                .h(px(18.0))
                .child(div().w_full().h(px(1.0)).bg(t.border_strong))
                .into_any_element()
        } else if is_merged && !is_cur && !is_code && !is_fm {
            self.render_merged_preview_line(tab_idx, row_idx, line, syntax, cx)
        } else {
            let hl = build_editor_inline_highlights(line, syntax, is_md, t);
            let display = if line.is_empty() {
                " ".to_string()
            } else {
                line.to_string()
            };
            let styled = if hl.is_empty() {
                StyledText::new(display)
            } else {
                StyledText::new(display).with_highlights(hl)
            };
            let layout_handle = styled.layout().clone();

            div()
                .flex_1()
                .w_full()
                .min_w_0()
                .cursor_text()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.focus_handle.focus(window);
                        this.input_focus = InputFocus::Editor;
                        if let Some(tab) = this.tabs.get_mut(tab_idx) {
                            tab.preview_selection = None;
                            if let Some(raw) = tab.buffer.lines.get(row_idx) {
                                let col = if raw.is_empty() {
                                    0
                                } else {
                                    let byte_ix = match layout_handle.index_for_position(event.position)
                                    {
                                        Ok(ix) | Err(ix) => clamp_char_boundary(raw, ix),
                                    };
                                    raw[..byte_ix].chars().count()
                                };
                                tab.buffer.set_cursor(row_idx, col);
                            }
                        }
                        cx.notify();
                    }),
                )
                .child(styled)
                .into_any_element()
        };

        let line_body: AnyElement = if !is_md {
            // Plaintext `.txt` mode: clean line-number gutter + full soft-wrapping monospace text
            div()
                .flex()
                .items_start()
                .w_full()
                .min_w_0()
                .child(
                    div()
                        .w(px(40.0))
                        .flex_shrink_0()
                        .pr(px(10.0))
                        .text_right()
                        .font_family("monospace")
                        .text_xs()
                        .pt(px(2.0))
                        .text_color(if is_cur {
                            t.text_secondary
                        } else {
                            t.text_muted
                        })
                        .child(format!("{}", row_idx + 1)),
                )
                .child(line_el)
                .into_any_element()
        } else {
            line_el
        };

        let mut row_div = div()
            .id(SharedString::from(format!("red-line-{}", row_idx)))
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .px(px(10.0))
            .py(px(if is_code { 1.5 } else { 2.0 }))
            .rounded(px(5.0))
            .text_color(base_color)
            .when(is_vis, |el| el.bg(t.soft_bg(t.vim_visual)))
            .when(is_cur && is_focused && !is_vis, |el| {
                el.bg(if is_code {
                    t.bg_hover
                } else {
                    t.bg_elevated
                })
            })
            .when(!is_cur && !is_vis && is_math, |el| {
                el.bg(t.bg_elevated).rounded(px(5.0)).font_family("monospace")
            })
            .when(!is_md, |el| el.font_family("monospace").text_sm())
            .when(is_md && (is_code || is_fm), |el| {
                el.font_family("monospace").text_xs()
            })
            .when(is_md && !is_code && !is_fm, |el| match syntax {
                LineSyntaxKind::Heading(1) => el
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .pt(px(8.0))
                    .pb(px(3.0)),
                LineSyntaxKind::Heading(2) => el
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .pt(px(6.0))
                    .pb(px(2.0)),
                LineSyntaxKind::Heading(3) => el
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .pt(px(4.0))
                    .pb(px(1.0)),
                LineSyntaxKind::Heading(_) => el
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .pt(px(2.0)),
                _ => el.text_sm(),
            })
            .when(is_quote, |el| {
                el.border_l_2()
                    .border_color(t.accent_primary)
                    .pl(px(12.0))
                    .italic()
            })
            .when(is_md && syntax == LineSyntaxKind::CheckboxDone, |el| {
                el.line_through()
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.focus_handle.focus(window);
                    this.input_focus = InputFocus::Editor;
                    if let Some(tab) = this.tabs.get_mut(tab_idx) {
                        tab.preview_selection = None;
                        let end_col = tab
                            .buffer
                            .lines
                            .get(row_idx)
                            .map(|l| l.chars().count())
                            .unwrap_or(0);
                        tab.buffer.set_cursor(row_idx, end_col);
                    }
                    cx.notify();
                }),
            )
            .child(line_body);

        if let Some(img_path) = inline_img_path {
            row_div = row_div.child(
                div()
                    .pt(px(6.0))
                    .pb(px(4.0))
                    .child(
                        img(img_path)
                            .max_w(px(560.0))
                            .max_h(px(320.0))
                            .rounded(px(7.0))
                            .object_fit(ObjectFit::Contain),
                    ),
            );
        }

        row_div.into_any_element()
    }

    /// Render a non-active line in `Merged` (Live Preview) mode with syntax markers cleanly hidden,
    /// interactive checkboxes, rendered `$xx$` math, and click-anywhere-to-edit-in-place!
    fn render_merged_preview_line(
        &self,
        tab_idx: usize,
        row_idx: usize,
        line: &str,
        syntax: LineSyntaxKind,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let trimmed = line.trim();

        // Single-line display math `$$ ... $$`
        if trimmed.starts_with("$$") && trimmed.ends_with("$$") && trimmed.len() > 4 {
            let inner = &trimmed[2..trimmed.len() - 2];
            return div()
                .flex()
                .justify_center()
                .w_full()
                .py(px(6.0))
                .px(px(12.0))
                .rounded(px(7.0))
                .bg(t.bg_elevated)
                .font_family("monospace")
                .text_base()
                .text_color(t.accent_primary)
                .child(pretty_math_text(inner))
                .into_any_element();
        }

        // Interactive checkbox row (`- [ ] ` / `- [x] `)
        if matches!(
            syntax,
            LineSyntaxKind::CheckboxOpen | LineSyntaxKind::CheckboxDone
        ) {
            let is_done = syntax == LineSyntaxKind::CheckboxDone;
            let body_text = line
                .trim_start()
                .strip_prefix("- [x] ")
                .or_else(|| line.trim_start().strip_prefix("- [X] "))
                .or_else(|| line.trim_start().strip_prefix("- [ ] "))
                .unwrap_or(line);
            let (clean, hl) = build_merged_clean_text(body_text, t);
            let styled = if hl.is_empty() {
                StyledText::new(clean)
            } else {
                StyledText::new(clean).with_highlights(hl)
            };
            return div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .w_full()
                .child(
                    div()
                        .id(SharedString::from(format!("merged-cb-{}", row_idx)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(15.0))
                        .h(px(15.0))
                        .flex_shrink_0()
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if is_done {
                            t.success
                        } else {
                            t.border_strong
                        })
                        .when(is_done, |d| d.bg(t.success))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_checkbox_on_line(tab_idx, row_idx, cx);
                                cx.notify();
                            }),
                        )
                        .when(is_done, |d| {
                            d.text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xffffff))
                                .child("✓")
                        }),
                )
                .child(div().flex_1().min_w_0().child(styled))
                .into_any_element();
        }

        // Strip leading heading `# `, blockquote `> `, or bullet `- ` markers cleanly
        let content_src = match syntax {
            LineSyntaxKind::Heading(_) => {
                let s = line.trim_start();
                let hashes = s.bytes().take_while(|&b| b == b'#').count();
                s.get(hashes..).unwrap_or(s).trim_start()
            }
            LineSyntaxKind::BlockQuote => {
                let s = line.trim_start();
                s.strip_prefix("> ").or_else(|| s.strip_prefix('>')).unwrap_or(s)
            }
            LineSyntaxKind::ListItem => {
                let s = line.trim_start();
                s.strip_prefix("- ")
                    .or_else(|| s.strip_prefix("* "))
                    .or_else(|| s.strip_prefix("+ "))
                    .unwrap_or(s)
            }
            _ => line,
        };

        let (clean, hl) = build_merged_clean_text(content_src, t);
        let display = if clean.is_empty() {
            " ".to_string()
        } else {
            clean
        };
        let styled = if hl.is_empty() {
            StyledText::new(display)
        } else {
            StyledText::new(display).with_highlights(hl)
        };

        if syntax == LineSyntaxKind::ListItem {
            return div()
                .flex()
                .items_start()
                .gap(px(8.0))
                .w_full()
                .child(
                    div()
                        .text_color(t.accent_primary)
                        .font_weight(FontWeight::BOLD)
                        .child("•"),
                )
                .child(div().flex_1().min_w_0().child(styled))
                .into_any_element();
        }

        div()
            .flex_1()
            .min_w_0()
            .cursor_text()
            .child(styled)
            .into_any_element()
    }

    /// Structured interactive YAML Property Editor (add, edit, remove properties & list tags — no raw YAML needed!)
    fn render_yaml_card(
        &self,
        fm: Option<&ParsedFrontmatter>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let fields = fm.map(|f| f.fields.as_slice()).unwrap_or(&[]);
        let error = fm.and_then(|f| f.error.clone());
        let key_focused = self.input_focus == InputFocus::PropNewKey;
        let val_focused = self.input_focus == InputFocus::PropNewVal;
        let edit_focused = self.input_focus == InputFocus::PropEditVal;

        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(12.0))
            .rounded(px(9.0))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_subtle)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| {
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_muted)
                            .child(self.tr("editor.properties_upper")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("prop-add-btn")
                                    .px(px(7.0))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(t.accent_soft)
                                    .hover(|s| s.bg(t.bg_selected))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.accent_primary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_add_property();
                                        cx.notify();
                                    }))
                                    .child(self.tr("editor.add_property")),
                            )
                            .child(
                                div()
                                    .id("collapse-yaml-card")
                                    .px(px(5.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.yaml_collapsed = true;
                                        this.cancel_property_edit();
                                        cx.notify();
                                    }))
                                    .child(self.tr("editor.hide")),
                            ),
                    ),
            )
            .when_some(error, |el, err| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(t.tag_emergency)
                        .child(format!("YAML parse warning: {}", err)),
                )
            })
            .when(fields.is_empty() && !self.prop_adding, |el| {
                el.child(
                    div()
                        .py(px(4.0))
                        .text_xs()
                        .text_color(t.text_muted)
                        .child(self.tr("editor.no_properties")),
                )
            })
            .children(fields.iter().enumerate().map(|(fi, field)| {
                let key = field.key.clone();
                let is_tags_field =
                    key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag");
                let is_editing = self.prop_edit_idx == Some(fi);

                let val_el: AnyElement = if is_editing {
                    div()
                        .flex()
                        .items_center()
                        .flex_1()
                        .min_w_0()
                        .gap(px(5.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("prop-edit-in-{}", fi)))
                                .relative()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .px(px(7.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .bg(t.bg_input)
                                .border_1()
                                .border_color(if edit_focused {
                                    t.accent_primary
                                } else {
                                    t.border_strong
                                })
                                .cursor_text()
                                .text_xs()
                                .when(edit_focused, |d| {
                                    d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.input_focus = InputFocus::PropEditVal;
                                    cx.notify();
                                }))
                                .child(self.prop_edit_val.render_content(
                                    self.tr("editor.prop_val_placeholder"),
                                    edit_focused,
                                    t,
                                    px(13.0),
                                )),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("prop-edit-ok-{}", fi)))
                                .px(px(7.0))
                                .py(px(2.5))
                                .rounded(px(5.0))
                                .bg(t.accent_primary)
                                .text_color(rgb(0xffffff))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_edit_property(cx);
                                    cx.notify();
                                }))
                                .child(self.tr("editor.apply")),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("prop-edit-cancel-{}", fi)))
                                .px(px(6.0))
                                .py(px(2.5))
                                .rounded(px(5.0))
                                .hover(|s| s.bg(t.bg_hover))
                                .text_color(t.text_muted)
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_property_edit();
                                    cx.notify();
                                }))
                                .child(self.tr("editor.cancel")),
                        )
                        .into_any_element()
                } else {
                    match &field.value {
                        YamlDisplayValue::Scalar(s) => div()
                            .id(SharedString::from(format!("prop-val-{}", fi)))
                            .flex_1()
                            .min_w_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .hover(|st| st.bg(t.bg_hover))
                            .cursor_text()
                            .text_xs()
                            .text_color(if s.is_empty() {
                                t.text_muted
                            } else {
                                t.text_primary
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_edit_property(fi);
                                cx.notify();
                            }))
                            .child(if s.is_empty() {
                                "—".to_string()
                            } else {
                                s.clone()
                            })
                            .into_any_element(),
                        YamlDisplayValue::List(items) => div()
                            .id(SharedString::from(format!("prop-list-{}", fi)))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.0))
                            .px(px(4.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .hover(|st| st.bg(t.bg_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.start_edit_property(fi);
                                cx.notify();
                            }))
                            .children(items.iter().enumerate().map(|(ii, item)| {
                                let c = t.tag_color(item);
                                let clean_tag = item.trim_start_matches('#').to_string();
                                let label = if is_tags_field {
                                    format!("#{}", clean_tag)
                                } else {
                                    item.clone()
                                };
                                div()
                                    .id(SharedString::from(format!("yaml-chip-{}-{}", fi, ii)))
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .pl(px(7.0))
                                    .pr(px(4.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(t.soft_bg(c))
                                    .text_color(c)
                                    .text_xs()
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "yaml-chip-lbl-{}-{}",
                                                fi, ii
                                            )))
                                            .when(is_tags_field, |d| {
                                                d.cursor_pointer().on_click(cx.listener(
                                                    move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.open_tag_in_sidebar(&clean_tag);
                                                        cx.notify();
                                                    },
                                                ))
                                            })
                                            .child(label),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "yaml-chip-rm-{}-{}",
                                                fi, ii
                                            )))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .w(px(13.0))
                                            .h(px(13.0))
                                            .rounded_full()
                                            .hover(|s| s.bg(t.bg_hover))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.remove_property_list_item(fi, ii, cx);
                                                cx.notify();
                                            }))
                                            .child(icon(Icon::Close, px(9.0), c)),
                                    )
                            }))
                            .child(
                                div()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded_full()
                                    .text_size(px(10.5))
                                    .text_color(t.text_muted)
                                    .child("+"),
                            )
                            .into_any_element(),
                    }
                };

                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .w(px(92.0))
                            .flex_shrink_0()
                            .truncate()
                            .text_xs()
                            .text_color(t.text_muted)
                            .child(format!("{}:", key)),
                    )
                    .child(val_el)
                    .when(!is_editing, |el| {
                        el.child(
                            div()
                                .id(SharedString::from(format!("prop-del-{}", fi)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(18.0))
                                .h(px(18.0))
                                .flex_shrink_0()
                                .rounded(px(4.0))
                                .hover(|s| s.bg(t.bg_hover))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_property(fi, cx);
                                    cx.notify();
                                }))
                                .child(icon(Icon::Close, px(10.5), t.text_muted)),
                        )
                    })
            }))
            // Inline "+ Add Property" editor row
            .when(self.prop_adding, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .pt(px(4.0))
                        .border_t_1()
                        .border_color(t.border_subtle)
                        .child(
                            div()
                                .id("prop-new-key-in")
                                .relative()
                                .flex()
                                .items_center()
                                .w(px(136.0))
                                .flex_shrink_0()
                                .px(px(7.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .bg(t.bg_input)
                                .border_1()
                                .border_color(if key_focused {
                                    t.accent_primary
                                } else {
                                    t.border_strong
                                })
                                .cursor_text()
                                .text_xs()
                                .when(key_focused, |d| {
                                    d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.input_focus = InputFocus::PropNewKey;
                                    cx.notify();
                                }))
                                .child(self.prop_new_key.render_content(
                                    self.tr("editor.prop_key_placeholder"),
                                    key_focused,
                                    t,
                                    px(13.0),
                                )),
                        )
                        .child(
                            div()
                                .id("prop-new-val-in")
                                .relative()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .px(px(7.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .bg(t.bg_input)
                                .border_1()
                                .border_color(if val_focused {
                                    t.accent_primary
                                } else {
                                    t.border_strong
                                })
                                .cursor_text()
                                .text_xs()
                                .when(val_focused, |d| {
                                    d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.input_focus = InputFocus::PropNewVal;
                                    cx.notify();
                                }))
                                .child(self.prop_new_val.render_content(
                                    self.tr("editor.prop_val_placeholder"),
                                    val_focused,
                                    t,
                                    px(13.0),
                                )),
                        )
                        .child(
                            div()
                                .id("prop-add-confirm")
                                .px(px(8.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .bg(t.accent_primary)
                                .text_color(rgb(0xffffff))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.commit_add_property(cx);
                                    cx.notify();
                                }))
                                .child(self.tr("editor.apply")),
                        )
                        .child(
                            div()
                                .id("prop-add-cancel")
                                .px(px(6.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .hover(|s| s.bg(t.bg_hover))
                                .text_color(t.text_muted)
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_property_edit();
                                    cx.notify();
                                }))
                                .child(self.tr("editor.cancel")),
                        ),
                )
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_preview_pane(
        &self,
        tab_idx: usize,
        kind: NoteKind,
        frontmatter: Option<&ParsedFrontmatter>,
        blocks: &[MdBlock],
        raw_text: &str,
        image_paths: &HashMap<String, Option<PathBuf>>,
        centered_reading: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let capped_blocks = &blocks[..blocks.len().min(MAX_PREVIEW_BLOCKS)];
        let remaining_blocks = blocks.len().saturating_sub(capped_blocks.len());

        // Refresh live TextLayout registry for this render frame so selection hit-testing is exact
        self.tabs[tab_idx].preview_layouts.borrow_mut().clear();

        let inner = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .when(centered_reading, |el| el.max_w(px(740.0)).mx_auto())
            .gap(px(12.0))
            .when(
                kind == NoteKind::Markdown
                    && self.editor_mode == EditorMode::View
                    && !self.yaml_collapsed
                    && (frontmatter.is_some() || self.prop_adding),
                |inner| inner.child(self.render_yaml_card(frontmatter, cx)),
            )
            .when(kind == NoteKind::PlainText, |el| {
                let preview: String = raw_text.chars().take(24_000).collect();
                let selectable = self.render_selectable_text(
                    tab_idx,
                    0,
                    preview,
                    Vec::new(),
                    cx,
                );
                el.child(
                    div()
                        .p(px(16.0))
                        .rounded(px(9.0))
                        .bg(t.bg_code)
                        .border_1()
                        .border_color(t.border_subtle)
                        .font_family("monospace")
                        .text_sm()
                        .text_color(t.text_primary)
                        .child(selectable),
                )
            })
            .when(kind == NoteKind::Markdown, |el| {
                el.children(capped_blocks.iter().enumerate().map(|(bi, block)| {
                    self.render_md_block(tab_idx, bi, block, image_paths, cx)
                }))
                .when(remaining_blocks > 0, |inner| {
                    inner.child(
                        div()
                            .p(px(10.0))
                            .rounded(px(6.0))
                            .bg(t.bg_elevated)
                            .text_xs()
                            .text_color(t.text_muted)
                            .child(format!(
                                "… {} additional markdown blocks truncated in preview for smooth rendering.",
                                remaining_blocks
                            )),
                    )
                })
            });

        div()
            .id("preview-pane-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.tabs[tab_idx].preview_scroll_handle)
            .bg(t.bg_canvas)
            .px(px(if centered_reading { 40.0 } else { 26.0 }))
            .py(px(26.0))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.show_preview_context_menu(event.position, window, cx);
                }),
            )
            .child(inner)
    }

    /// Build a selectable `StyledText` block with native I-beam cursor, click/drag/double-click/
    /// triple-click selection, Shift-extend, and preserved rich highlights under the selection tint.
    fn render_selectable_text(
        &self,
        tab_idx: usize,
        block_idx: usize,
        text: String,
        base_highlights: Vec<(Range<usize>, HighlightStyle)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.render_selectable_text_with_sep(tab_idx, block_idx, text, base_highlights, "\n\n", cx)
    }

    fn render_selectable_text_with_sep(
        &self,
        tab_idx: usize,
        sel_id: usize,
        text: String,
        base_highlights: Vec<(Range<usize>, HighlightStyle)>,
        join_sep: &'static str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let sel_range = self.tabs[tab_idx].preview_selection_range_for_block(sel_id, text.len());
        let final_highlights = if let Some(sel) = sel_range {
            merge_selection_highlight(base_highlights, sel, t.selection_bg.into())
        } else {
            base_highlights
        };

        let styled = if final_highlights.is_empty() {
            StyledText::new(text.clone())
        } else {
            StyledText::new(text.clone()).with_highlights(final_highlights)
        };
        let layout_handle = styled.layout().clone();
        self.tabs[tab_idx]
            .preview_layouts
            .borrow_mut()
            .insert(sel_id, (text, layout_handle.clone(), join_sep));

        div()
            .w_full()
            .min_w_0()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.focus_handle.focus(window);
                    let Some(tab) = this.tabs.get_mut(tab_idx) else {
                        return;
                    };
                    let raw_text = tab
                        .preview_layouts
                        .borrow()
                        .get(&sel_id)
                        .map(|(s, _, _)| s.clone())
                        .unwrap_or_default();
                    let offset = match layout_handle.index_for_position(event.position) {
                        Ok(ix) | Err(ix) => clamp_char_boundary(&raw_text, ix),
                    };

                    if event.click_count >= 3 {
                        tab.preview_selection = Some(PreviewSelection {
                            anchor: PreviewPos {
                                block_idx: sel_id,
                                byte_offset: 0,
                            },
                            head: PreviewPos {
                                block_idx: sel_id,
                                byte_offset: raw_text.len(),
                            },
                        });
                        this.preview_dragging = false;
                    } else if event.click_count == 2 {
                        let range = word_bounds_at(&raw_text, offset);
                        tab.preview_selection = Some(PreviewSelection {
                            anchor: PreviewPos {
                                block_idx: sel_id,
                                byte_offset: range.start,
                            },
                            head: PreviewPos {
                                block_idx: sel_id,
                                byte_offset: range.end,
                            },
                        });
                        this.preview_dragging = false;
                    } else if event.modifiers.shift {
                        let anchor = tab
                            .preview_selection
                            .map(|s| s.anchor)
                            .unwrap_or(PreviewPos {
                                block_idx: sel_id,
                                byte_offset: offset,
                            });
                        tab.preview_selection = Some(PreviewSelection {
                            anchor,
                            head: PreviewPos {
                                block_idx: sel_id,
                                byte_offset: offset,
                            },
                        });
                        this.preview_dragging = true;
                    } else {
                        let pos = PreviewPos {
                            block_idx: sel_id,
                            byte_offset: offset,
                        };
                        tab.preview_selection = Some(PreviewSelection {
                            anchor: pos,
                            head: pos,
                        });
                        this.preview_dragging = true;
                    }
                    cx.notify();
                }),
            )
            .child(styled)
    }

    fn render_md_block(
        &self,
        tab_idx: usize,
        block_idx: usize,
        block: &MdBlock,
        image_paths: &HashMap<String, Option<PathBuf>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let base_sel_id = block_idx * PREVIEW_BLOCK_STRIDE;

        match block {
            MdBlock::Heading { level, text } => {
                let mut d = div()
                    .w_full()
                    .min_w_0()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_primary)
                    .pt(px(if *level <= 2 { 10.0 } else { 5.0 }));
                d = match level {
                    1 => d
                        .text_2xl()
                        .pb(px(8.0))
                        .border_b_1()
                        .border_color(t.border_subtle),
                    2 => d
                        .text_xl()
                        .pb(px(4.0))
                        .border_b_1()
                        .border_color(t.border_subtle),
                    3 => d.text_lg(),
                    _ => d.text_base(),
                };
                d.child(self.render_selectable_text(tab_idx, base_sel_id, text.clone(), Vec::new(), cx))
                    .into_any_element()
            }
            MdBlock::Paragraph(inlines) => {
                self.render_inlines(tab_idx, base_sel_id, inlines, false, cx)
            }
            MdBlock::ListItem {
                depth,
                ordered,
                checked,
                line_hint,
                inlines,
            } => {
                let indent = px(depth.saturating_mul(18) as f32);
                let marker: AnyElement = if let Some(is_checked) = checked {
                    let cb_idx = *line_hint;
                    div()
                        .id(SharedString::from(format!("md-cb-{}-{}", block_idx, cb_idx)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(20.0))
                        .h(px(20.0))
                        .flex_shrink_0()
                        .rounded(px(5.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(tab) = this.active_tab_mut() {
                                let cur = tab.buffer.to_text();
                                if let Some(updated) = toggle_checkbox_at(&cur, cb_idx) {
                                    let vim_on = tab.buffer.vim_enabled;
                                    let next_ver = tab.buffer.version.wrapping_add(1);
                                    tab.buffer = VimBuffer::from_text(&updated, vim_on);
                                    tab.buffer.dirty = true;
                                    tab.buffer.version = next_ver;
                                    this.save_active_note(cx);
                                    cx.notify();
                                }
                            }
                        }))
                        .child(icon(
                            if *is_checked {
                                Icon::CheckSquare
                            } else {
                                Icon::Square
                            },
                            px(14.5),
                            if *is_checked {
                                t.success
                            } else {
                                t.text_muted
                            },
                        ))
                        .into_any_element()
                } else if let Some(num) = ordered {
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(t.text_muted)
                        .child(format!("{}.", num))
                        .into_any_element()
                } else {
                    div()
                        .flex_shrink_0()
                        .pt(px(7.0))
                        .child(
                            div()
                                .w(px(4.5))
                                .h(px(4.5))
                                .rounded(px(99.0))
                                .bg(t.accent_primary),
                        )
                        .into_any_element()
                };

                div()
                    .flex()
                    .items_start()
                    .w_full()
                    .min_w_0()
                    .gap(px(9.0))
                    .pl(indent)
                    .child(marker)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.render_inlines(
                                tab_idx,
                                base_sel_id,
                                inlines,
                                checked == &Some(true),
                                cx,
                            )),
                    )
                    .into_any_element()
            }
            MdBlock::CodeBlock { language, code } => {
                let code_trimmed = code.trim_end().to_string();
                let code_copy = code_trimmed.clone();
                let lang_label = if language.is_empty() {
                    "code".to_string()
                } else {
                    language.clone()
                };
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .rounded(px(9.0))
                    .bg(t.bg_code)
                    .border_1()
                    .border_color(t.border_subtle)
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(12.0))
                            .py(px(6.0))
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.accent_primary)
                                    .child(lang_label),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("copy-code-{}", block_idx)))
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .px(px(7.0))
                                    .py(px(2.0))
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            code_copy.clone(),
                                        ));
                                        this.notify_toast("Copied code block", cx);
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Copy, px(11.5), t.text_muted))
                                    .child("Copy"),
                            ),
                    )
                    .child(
                        div()
                            .p(px(12.0))
                            .font_family("monospace")
                            .text_xs()
                            .text_color(t.text_primary)
                            .child(self.render_selectable_text(
                                tab_idx,
                                base_sel_id,
                                code_trimmed,
                                Vec::new(),
                                cx,
                            )),
                    )
                    .into_any_element()
            }
            MdBlock::MathBlock(tex) => div()
                .flex()
                .justify_center()
                .w_full()
                .min_w_0()
                .px(px(16.0))
                .py(px(12.0))
                .rounded(px(9.0))
                .bg(t.bg_elevated)
                .border_1()
                .border_color(t.border_subtle)
                .font_family("monospace")
                .text_base()
                .text_color(t.accent_primary)
                .child(self.render_selectable_text(
                    tab_idx,
                    base_sel_id,
                    pretty_math_text(tex),
                    Vec::new(),
                    cx,
                ))
                .into_any_element(),
            MdBlock::BlockQuote(text) => div()
                .w_full()
                .min_w_0()
                .pl(px(14.0))
                .pr(px(12.0))
                .py(px(9.0))
                .border_l_2()
                .border_color(t.accent_primary)
                .bg(t.bg_elevated)
                .rounded_r(px(7.0))
                .text_sm()
                .italic()
                .text_color(t.text_secondary)
                .child(self.render_selectable_text(tab_idx, base_sel_id, text.clone(), Vec::new(), cx))
                .into_any_element(),
            MdBlock::Table { headers, rows } => {
                let cols = headers
                    .len()
                    .max(rows.iter().map(|r| r.len()).max().unwrap_or(0))
                    .max(1);
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .rounded(px(9.0))
                    .border_1()
                    .border_color(t.border_subtle)
                    .overflow_hidden()
                    .when(!headers.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .w_full()
                                .bg(t.bg_elevated)
                                .border_b_1()
                                .border_color(t.border_strong)
                                .children(headers.iter().enumerate().map(|(ci, h)| {
                                    let cell_id = base_sel_id + ci;
                                    let sep = if ci == 0 { "\n\n" } else { "\t" };
                                    let cell_el: AnyElement = if h.is_empty() {
                                        div().child(" ").into_any_element()
                                    } else {
                                        self.render_selectable_text_with_sep(
                                            tab_idx,
                                            cell_id,
                                            h.clone(),
                                            Vec::new(),
                                            sep,
                                            cx,
                                        )
                                        .into_any_element()
                                    };
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .px(px(10.0))
                                        .py(px(6.5))
                                        .when(ci > 0, |d| {
                                            d.border_l_1().border_color(t.border_subtle)
                                        })
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_primary)
                                        .child(cell_el)
                                })),
                        )
                    })
                    .children(rows.iter().enumerate().map(|(ri, row)| {
                        div()
                            .flex()
                            .w_full()
                            .when(ri % 2 == 1, |d| d.bg(t.bg_sidebar))
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .children(row.iter().enumerate().map(|(ci, cell)| {
                                let cell_id = base_sel_id + (ri + 1) * cols + ci;
                                let sep = if ci == 0 {
                                    if headers.is_empty() && ri == 0 {
                                        "\n\n"
                                    } else {
                                        "\n"
                                    }
                                } else {
                                    "\t"
                                };
                                let cell_el: AnyElement = if cell.is_empty() {
                                    div().child(" ").into_any_element()
                                } else {
                                    self.render_selectable_text_with_sep(
                                        tab_idx,
                                        cell_id,
                                        cell.clone(),
                                        Vec::new(),
                                        sep,
                                        cx,
                                    )
                                    .into_any_element()
                                };
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .when(ci > 0, |d| {
                                        d.border_l_1().border_color(t.border_subtle)
                                    })
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .child(cell_el)
                            }))
                    }))
                    .into_any_element()
            }
            MdBlock::Image { alt, path } => {
                if let Some(Some(resolved)) = image_paths.get(path) {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .p(px(8.0))
                        .rounded(px(9.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_subtle)
                        .child(
                            img(resolved.clone())
                                .max_w(px(560.0))
                                .max_h(px(380.0))
                                .rounded(px(6.0)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(t.text_muted)
                                .child(format!("{}  ({})", alt, path)),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .p(px(10.0))
                        .rounded(px(7.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_subtle)
                        .text_xs()
                        .text_color(t.text_muted)
                        .child(icon(Icon::Image, px(14.0), t.text_muted))
                        .child(format!("Image not found locally: {} ({})", path, alt))
                        .into_any_element()
                }
            }
            MdBlock::ThematicBreak => div()
                .w_full()
                .h(px(1.0))
                .my(px(6.0))
                .bg(t.border_subtle)
                .into_any_element(),
        }
    }

    /// Render inline runs cleanly with native word-wrapping AND full mouse text selection!
    fn render_inlines(
        &self,
        tab_idx: usize,
        block_idx: usize,
        inlines: &[MdInline],
        strike_all: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;
        let has_interactive = inlines
            .iter()
            .any(|i| matches!(i, MdInline::WikiLink { .. } | MdInline::Tag(_)));

        if !has_interactive {
            let mut full_text = String::new();
            let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();

            for inline in inlines {
                let start = full_text.len();
                match inline {
                    MdInline::Text(s) => full_text.push_str(s),
                    MdInline::Strong(s) => {
                        full_text.push_str(s);
                        highlights.push((
                            start..full_text.len(),
                            HighlightStyle {
                                color: Some(t.text_primary.into()),
                                font_weight: Some(FontWeight::BOLD),
                                ..Default::default()
                            },
                        ));
                    }
                    MdInline::Emphasis(s) => {
                        full_text.push_str(s);
                        highlights.push((
                            start..full_text.len(),
                            HighlightStyle {
                                color: Some(t.text_primary.into()),
                                font_style: Some(FontStyle::Italic),
                                ..Default::default()
                            },
                        ));
                    }
                    MdInline::Strikethrough(s) => {
                        full_text.push_str(s);
                        highlights.push((
                            start..full_text.len(),
                            HighlightStyle {
                                color: Some(t.text_muted.into()),
                                strikethrough: Some(StrikethroughStyle {
                                    thickness: px(1.0),
                                    color: Some(t.text_muted.into()),
                                }),
                                ..Default::default()
                            },
                        ));
                    }
                    MdInline::Code(s) => {
                        full_text.push(' ');
                        full_text.push_str(s);
                        full_text.push(' ');
                        highlights.push((
                            start..full_text.len(),
                            HighlightStyle {
                                color: Some(t.accent_primary.into()),
                                background_color: Some(t.bg_code.into()),
                                ..Default::default()
                            },
                        ));
                    }
                    MdInline::Math(tex) => {
                        full_text.push(' ');
                        full_text.push_str(&pretty_math_text(tex));
                        full_text.push(' ');
                        highlights.push((
                            start..full_text.len(),
                            HighlightStyle {
                                color: Some(t.accent_primary.into()),
                                background_color: Some(t.accent_soft.into()),
                                font_style: Some(FontStyle::Italic),
                                ..Default::default()
                            },
                        ));
                    }
                    MdInline::Link { text, .. } => {
                        full_text.push_str(text);
                        highlights.push((
                            start..full_text.len(),
                            HighlightStyle {
                                color: Some(t.accent_primary.into()),
                                underline: Some(UnderlineStyle {
                                    thickness: px(1.0),
                                    color: Some(t.accent_primary.into()),
                                    wavy: false,
                                }),
                                ..Default::default()
                            },
                        ));
                    }
                    MdInline::WikiLink { .. } | MdInline::Tag(_) => {}
                }
            }

            return div()
                .w_full()
                .min_w_0()
                .text_sm()
                .line_height(relative(1.55))
                .text_color(if strike_all {
                    t.text_muted
                } else {
                    t.text_secondary
                })
                .when(strike_all, |d| d.line_through())
                .child(self.render_selectable_text(tab_idx, block_idx, full_text, highlights, cx))
                .into_any_element();
        }

        // Mixed paragraph containing clickable [[WikiLink]] or #tag pills
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .w_full()
            .min_w_0()
            .gap(px(4.0))
            .text_sm()
            .text_color(if strike_all {
                t.text_muted
            } else {
                t.text_secondary
            })
            .when(strike_all, |d| d.line_through())
            .children(inlines.iter().enumerate().map(|(ii, inline)| match inline {
                MdInline::Text(s) => div()
                    .max_w_full()
                    .min_w_0()
                    .child(s.clone())
                    .into_any_element(),
                MdInline::Strong(s) => div()
                    .max_w_full()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_primary)
                    .child(s.clone())
                    .into_any_element(),
                MdInline::Emphasis(s) => div()
                    .max_w_full()
                    .italic()
                    .text_color(t.text_primary)
                    .child(s.clone())
                    .into_any_element(),
                MdInline::Strikethrough(s) => div()
                    .max_w_full()
                    .line_through()
                    .text_color(t.text_muted)
                    .child(s.clone())
                    .into_any_element(),
                MdInline::Code(s) => div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(t.bg_code)
                    .border_1()
                    .border_color(t.border_subtle)
                    .font_family("monospace")
                    .text_xs()
                    .text_color(t.accent_primary)
                    .child(s.clone())
                    .into_any_element(),
                MdInline::Math(tex) => div()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(5.0))
                    .bg(t.accent_soft)
                    .font_family("monospace")
                    .italic()
                    .text_xs()
                    .text_color(t.accent_primary)
                    .child(pretty_math_text(tex))
                    .into_any_element(),
                MdInline::Link { text, .. } => div()
                    .text_color(t.accent_primary)
                    .underline()
                    .child(text.clone())
                    .into_any_element(),
                MdInline::WikiLink { target, alias } => {
                    let tgt = target.clone();
                    div()
                        .id(SharedString::from(format!("wikilink-{}-{}", block_idx, ii)))
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(5.0))
                        .bg(t.accent_soft)
                        .text_color(t.accent_primary)
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg_selected))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_wikilink(&tgt, cx);
                            cx.notify();
                        }))
                        .child(alias.clone())
                        .into_any_element()
                }
                MdInline::Tag(tag) => {
                    let c = t.tag_color(tag.trim_start_matches('#'));
                    let tag_target = tag.clone();
                    div()
                        .id(SharedString::from(format!("md-tag-{}-{}", block_idx, ii)))
                        .px(px(7.0))
                        .py(px(1.0))
                        .rounded(px(99.0))
                        .bg(t.soft_bg(c))
                        .text_color(c)
                        .text_xs()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_tag_in_sidebar(&tag_target);
                            cx.notify();
                        }))
                        .child(tag.clone())
                        .into_any_element()
                }
            }))
            .into_any_element()
    }
}

/// Overlay a selection background range onto sorted non-overlapping `base` highlight ranges,
/// guaranteeing strictly sorted, non-overlapping output required by `StyledText::with_highlights`.
pub fn merge_selection_highlight(
    base: Vec<(Range<usize>, HighlightStyle)>,
    sel: Range<usize>,
    sel_bg: Hsla,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if sel.start >= sel.end {
        return base;
    }
    let sel_style = HighlightStyle {
        background_color: Some(sel_bg),
        ..Default::default()
    };
    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(base.len() + 3);
    let mut sel_cursor = sel.start;

    for (r, style) in base {
        if r.start >= r.end {
            continue;
        }
        // Entirely before selection
        if r.end <= sel.start {
            out.push((r, style));
            continue;
        }
        // Entirely after selection
        if r.start >= sel.end {
            if sel_cursor < sel.end {
                out.push((sel_cursor..sel.end, sel_style));
                sel_cursor = sel.end;
            }
            out.push((r, style));
            continue;
        }
        // Overlaps selection: emit leading gap inside selection if needed
        let overlap_start = r.start.max(sel.start);
        let overlap_end = r.end.min(sel.end);

        if r.start < sel.start {
            out.push((r.start..sel.start, style));
        } else if sel_cursor < overlap_start {
            out.push((sel_cursor..overlap_start, sel_style));
        }

        let mut merged = style;
        merged.background_color = Some(sel_bg);
        out.push((overlap_start..overlap_end, merged));
        sel_cursor = overlap_end;

        if r.end > sel.end {
            out.push((sel.end..r.end, style));
        }
    }

    if sel_cursor < sel.end {
        out.push((sel_cursor..sel.end, sel_style));
    }

    out
}

/// Convert parsed inline Markdown tokens into GPUI `HighlightStyle` ranges for the merged live editor.
fn build_editor_inline_highlights(
    line: &str,
    syntax: LineSyntaxKind,
    is_md: bool,
    t: Theme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if !is_md
        || line.is_empty()
        || matches!(
            syntax,
            LineSyntaxKind::CodeFence
                | LineSyntaxKind::CodeBody
                | LineSyntaxKind::FrontmatterFence
                | LineSyntaxKind::FrontmatterKey
        )
    {
        return Vec::new();
    }

    let spans = parse_inline_syntax_spans(line);
    let mut out = Vec::with_capacity(spans.len());
    for (range, kind) in spans {
        let style = match kind {
            InlineTokenKind::SyntaxDim => HighlightStyle {
                color: Some(t.text_muted.into()),
                font_weight: Some(FontWeight::NORMAL),
                ..Default::default()
            },
            InlineTokenKind::Bold => HighlightStyle {
                color: Some(t.text_primary.into()),
                font_weight: Some(FontWeight::BOLD),
                ..Default::default()
            },
            InlineTokenKind::Italic => HighlightStyle {
                color: Some(t.text_primary.into()),
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            InlineTokenKind::Strike => HighlightStyle {
                color: Some(t.text_muted.into()),
                strikethrough: Some(StrikethroughStyle {
                    thickness: px(1.0),
                    color: Some(t.text_muted.into()),
                }),
                ..Default::default()
            },
            InlineTokenKind::Code => HighlightStyle {
                color: Some(t.syntax_code.into()),
                background_color: Some(t.bg_code.into()),
                ..Default::default()
            },
            InlineTokenKind::Math => HighlightStyle {
                color: Some(t.accent_primary.into()),
                background_color: Some(t.accent_soft.into()),
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            InlineTokenKind::Link => HighlightStyle {
                color: Some(t.accent_primary.into()),
                underline: Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(t.accent_primary.into()),
                    wavy: false,
                }),
                ..Default::default()
            },
            InlineTokenKind::Tag => {
                let tag_name = line[range.clone()].trim_start_matches('#');
                let col = t.tag_color(tag_name);
                HighlightStyle {
                    color: Some(col.into()),
                    background_color: Some(t.soft_bg(col).into()),
                    ..Default::default()
                }
            }
        };
        out.push((range, style));
    }
    out
}

/// Convert a Markdown line into clean preview text (stripping inline `**`, `*`, `` ` ``, `~~`,
/// `$...$`) with corresponding `HighlightStyle` spans for `Merged` Live Preview mode.
fn build_merged_clean_text(line: &str, t: Theme) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let spans = parse_inline_syntax_spans(line);
    if spans.is_empty() {
        return (line.to_string(), Vec::new());
    }

    let mut out = String::with_capacity(line.len());
    let mut hl = Vec::new();
    let mut cursor = 0usize;

    for (range, kind) in spans {
        if range.start > cursor {
            out.push_str(&line[cursor..range.start]);
        }
        let slice = &line[range.clone()];
        match kind {
            InlineTokenKind::SyntaxDim => {
                // Hide raw syntax markers in Merged Live mode!
            }
            InlineTokenKind::Bold => {
                let s = out.len();
                out.push_str(slice);
                hl.push((
                    s..out.len(),
                    HighlightStyle {
                        color: Some(t.text_primary.into()),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    },
                ));
            }
            InlineTokenKind::Italic => {
                let s = out.len();
                out.push_str(slice);
                hl.push((
                    s..out.len(),
                    HighlightStyle {
                        color: Some(t.text_primary.into()),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    },
                ));
            }
            InlineTokenKind::Strike => {
                let s = out.len();
                out.push_str(slice);
                hl.push((
                    s..out.len(),
                    HighlightStyle {
                        color: Some(t.text_muted.into()),
                        strikethrough: Some(StrikethroughStyle {
                            thickness: px(1.0),
                            color: Some(t.text_muted.into()),
                        }),
                        ..Default::default()
                    },
                ));
            }
            InlineTokenKind::Code => {
                let s = out.len();
                out.push(' ');
                out.push_str(slice);
                out.push(' ');
                hl.push((
                    s..out.len(),
                    HighlightStyle {
                        color: Some(t.syntax_code.into()),
                        background_color: Some(t.bg_code.into()),
                        ..Default::default()
                    },
                ));
            }
            InlineTokenKind::Math => {
                let s = out.len();
                out.push(' ');
                out.push_str(&pretty_math_text(slice));
                out.push(' ');
                hl.push((
                    s..out.len(),
                    HighlightStyle {
                        color: Some(t.accent_primary.into()),
                        background_color: Some(t.accent_soft.into()),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    },
                ));
            }
            InlineTokenKind::Link => {
                let s = out.len();
                out.push_str(slice);
                hl.push((
                    s..out.len(),
                    HighlightStyle {
                        color: Some(t.accent_primary.into()),
                        underline: Some(UnderlineStyle {
                            thickness: px(1.0),
                            color: Some(t.accent_primary.into()),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                ));
            }
            InlineTokenKind::Tag => {
                let s = out.len();
                out.push_str(slice);
                let col = t.tag_color(slice.trim_start_matches('#'));
                hl.push((
                    s..out.len(),
                    HighlightStyle {
                        color: Some(col.into()),
                        background_color: Some(t.soft_bg(col).into()),
                        ..Default::default()
                    },
                ));
            }
        }
        cursor = range.end;
    }

    if cursor < line.len() {
        out.push_str(&line[cursor..]);
    }
    (out, hl)
}

/// Overlay an arbitrary `HighlightStyle` range (e.g. Vim block cursor or CJK IME underline)
/// onto sorted, non-overlapping `base` highlights for a single soft-wrapping `StyledText`.
fn merge_overlay_highlight(
    base: Vec<(Range<usize>, HighlightStyle)>,
    overlay: Range<usize>,
    overlay_style: HighlightStyle,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if overlay.start >= overlay.end {
        return base;
    }
    let apply_overlay = |mut dst: HighlightStyle| -> HighlightStyle {
        if overlay_style.color.is_some() {
            dst.color = overlay_style.color;
        }
        if overlay_style.background_color.is_some() {
            dst.background_color = overlay_style.background_color;
        }
        if overlay_style.font_weight.is_some() {
            dst.font_weight = overlay_style.font_weight;
        }
        if overlay_style.underline.is_some() {
            dst.underline = overlay_style.underline;
        }
        dst
    };

    let mut out: Vec<(Range<usize>, HighlightStyle)> = Vec::with_capacity(base.len() + 3);
    let mut cursor = overlay.start;

    for (r, style) in base {
        if r.start >= r.end {
            continue;
        }
        if r.end <= overlay.start {
            out.push((r, style));
            continue;
        }
        if r.start >= overlay.end {
            if cursor < overlay.end {
                out.push((cursor..overlay.end, overlay_style));
                cursor = overlay.end;
            }
            out.push((r, style));
            continue;
        }
        let ov_start = r.start.max(overlay.start);
        let ov_end = r.end.min(overlay.end);
        if r.start < overlay.start {
            out.push((r.start..overlay.start, style));
        } else if cursor < ov_start {
            out.push((cursor..ov_start, overlay_style));
        }
        out.push((ov_start..ov_end, apply_overlay(style)));
        cursor = ov_end;
        if r.end > overlay.end {
            out.push((overlay.end..r.end, style));
        }
    }
    if cursor < overlay.end {
        out.push((cursor..overlay.end, overlay_style));
    }
    out
}

/// Split strictly sorted, non-overlapping highlight ranges around a UTF-8 byte boundary `split`.
#[cfg(test)]
fn split_highlights_at(
    highlights: &[(Range<usize>, HighlightStyle)],
    split: usize,
) -> (
    Vec<(Range<usize>, HighlightStyle)>,
    Vec<(Range<usize>, HighlightStyle)>,
) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    for (r, style) in highlights {
        if r.end <= split {
            left.push((r.clone(), *style));
        } else if r.start >= split {
            right.push(((r.start - split)..(r.end - split), *style));
        } else {
            if r.start < split {
                left.push((r.start..split, *style));
            }
            if split < r.end {
                right.push((0..(r.end - split), *style));
            }
        }
    }
    (left, right)
}

/// Render the active cursor line as ONE SINGLE soft-wrapping `StyledText` with live inline
/// Markdown styles, Vim block cursor OR pixel-accurate wrapped Insert/Standard vertical caret,
/// underlined CJK IME composing text, and click-to-place cursor on any wrapped visual line!
#[allow(clippy::too_many_arguments)]
fn render_active_line_with_inline_styles(
    line: &str,
    syntax: LineSyntaxKind,
    is_md: bool,
    buf: &VimBuffer,
    cursor_color: Rgba,
    t: Theme,
    caret_height: Pixels,
    anchor: Rc<RefCell<Bounds<Pixels>>>,
    click_ctx: Option<(usize, usize, &mut Context<MiDWorkspace>)>,
) -> AnyElement {
    let base_hl = build_editor_inline_highlights(line, syntax, is_md, t);
    let char_count = line.chars().count();
    let col = buf.col.min(char_count);
    let byte_col = line
        .char_indices()
        .nth(col)
        .map(|(b, _)| b)
        .unwrap_or(line.len());

    // Append a trailing sentinel space so empty lines keep line height, EOL Vim block cursor
    // has a cell to highlight, and `position_for_index(line.len())` always lands cleanly!
    let display_text = format!("{} ", line);

    let is_vim_block =
        buf.marked_range.is_none() && buf.vim_enabled && buf.mode != VimMode::Insert;

    let (highlights, caret_byte): (Vec<(Range<usize>, HighlightStyle)>, Option<usize>) =
        if let Some(ref marked) = buf.marked_range {
            let s = clamp_char_boundary(line, marked.start);
            let e = clamp_char_boundary(line, marked.end).max(s);
            let hl = merge_overlay_highlight(
                base_hl,
                s..e,
                HighlightStyle {
                    color: Some(t.text_primary.into()),
                    background_color: Some(t.accent_soft.into()),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.5),
                        color: Some(cursor_color.into()),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            );
            (hl, Some(e))
        } else if is_vim_block {
            let next_byte = line[byte_col..]
                .chars()
                .next()
                .map(|c| byte_col + c.len_utf8())
                .unwrap_or(line.len() + 1);
            let hl = merge_overlay_highlight(
                base_hl,
                byte_col..next_byte,
                HighlightStyle {
                    color: Some(rgb(0x0d1016).into()),
                    background_color: Some(cursor_color.into()),
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
            );
            (hl, None)
        } else {
            (base_hl, Some(byte_col))
        };

    let styled = if highlights.is_empty() {
        StyledText::new(display_text)
    } else {
        StyledText::new(display_text).with_highlights(highlights)
    };
    let layout_for_caret = styled.layout().clone();
    let layout_for_click = styled.layout().clone();
    let anchor_for_canvas = anchor.clone();
    let anchor_byte = caret_byte.unwrap_or(byte_col);

    let mut container = div()
        .relative()
        .flex_1()
        .w_full()
        .min_w_0()
        .cursor_text()
        .child(track_ime_bounds(anchor))
        .child(styled)
        .child(
            canvas(
                move |_, _, _| {},
                move |_, _, window, _| {
                    if let Some(pt) = layout_for_caret.position_for_index(anchor_byte) {
                        let lh = layout_for_caret.line_height();
                        let ch = caret_height.min(lh);
                        let y_off = ((lh - ch) * 0.5).max(px(0.0));
                        let caret_bounds =
                            Bounds::new(point(pt.x, pt.y + y_off), size(px(2.0), ch));
                        *anchor_for_canvas.borrow_mut() = caret_bounds;
                        if caret_byte.is_some() {
                            window.paint_quad(fill(caret_bounds, cursor_color));
                        }
                    }
                },
            )
            .absolute()
            .inset_0(),
        );

    if let Some((tab_idx, row_idx, cx)) = click_ctx {
        container = container.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.focus_handle.focus(window);
                this.input_focus = InputFocus::Editor;
                if let Some(tab) = this.tabs.get_mut(tab_idx) {
                    tab.preview_selection = None;
                    if let Some(raw) = tab.buffer.lines.get(row_idx) {
                        let col = if raw.is_empty() {
                            0
                        } else {
                            let byte_ix =
                                match layout_for_click.index_for_position(event.position) {
                                    Ok(ix) | Err(ix) => clamp_char_boundary(raw, ix),
                                };
                            raw[..byte_ix].chars().count()
                        };
                        tab.buffer.set_cursor(row_idx, col);
                    }
                }
                cx.notify();
            }),
        );
    }

    container.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn merges_selection_highlight_without_overlaps() {
        let sel_bg: Hsla = rgba(0x2563eb40).into();
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let base = vec![(2..6, bold), (10..14, bold)];
        let merged = merge_selection_highlight(base, 4..12, sel_bg);

        assert_eq!(merged.len(), 5);
        assert_eq!(merged[0].0, 2..4);
        assert!(merged[0].1.background_color.is_none());
        assert_eq!(merged[1].0, 4..6);
        assert_eq!(merged[1].1.background_color, Some(sel_bg));
        assert_eq!(merged[1].1.font_weight, Some(FontWeight::BOLD));
        assert_eq!(merged[2].0, 6..10);
        assert_eq!(merged[2].1.background_color, Some(sel_bg));
        assert_eq!(merged[3].0, 10..12);
        assert_eq!(merged[3].1.background_color, Some(sel_bg));
        assert_eq!(merged[3].1.font_weight, Some(FontWeight::BOLD));
        assert_eq!(merged[4].0, 12..14);
        assert!(merged[4].1.background_color.is_none());
    }

    #[::core::prelude::v1::test]
    fn splits_inline_highlights_around_cursor_cleanly() {
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let (left, right) = split_highlights_at(&[(2..10, bold)], 6);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].0, 2..6);
        assert_eq!(right.len(), 1);
        assert_eq!(right[0].0, 0..4);
    }
}
