use crate::parser::{
    LineSyntaxKind, MdBlock, MdInline, ParsedFrontmatter, YamlDisplayValue, toggle_checkbox_at,
};
use crate::ui::{EditorMode, InputFocus, MiDWorkspace};
use crate::vault::NoteKind;
use crate::vim::{VimBuffer, VimMode};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::HashMap;
use std::path::PathBuf;

const MAX_PREVIEW_BLOCKS: usize = 400;

impl MiDWorkspace {
    pub fn render_editor_workspace(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;

        let Some(active_idx) = self.active_tab else {
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .h_full()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .bg(t.bg_canvas)
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_primary)
                        .child(if self.vault_loading {
                            "Loading vault..."
                        } else {
                            "No note open"
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(t.text_muted)
                        .child("Select a note in the sidebar, press Cmd/Ctrl+Shift+P, or create a new note"),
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
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(t.accent_primary)
                                    .text_color(rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_new_note("md");
                                        cx.notify();
                                    }))
                                    .child("+ New Markdown Note"),
                            )
                            .child(
                                div()
                                    .id("empty-open-pal")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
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
                                    .child("⌕ Goto Anywhere"),
                            ),
                    )
                })
                .into_any_element();
        };

        // Pre-cached frontmatter, blocks, and resolved image paths (zero re-parse or fs::exists on render!)
        let tab = &self.tabs[active_idx];
        let active_rel = tab.rel_path.clone();
        let note_kind = tab.kind;
        let frontmatter = tab.cached_frontmatter.as_ref();
        let blocks = &tab.cached_blocks;
        let raw_text = &tab.cached_raw;
        let image_paths = &tab.cached_image_paths;

        let effective_mode =
            if note_kind == NoteKind::PlainText && self.editor_mode == EditorMode::Dual {
                EditorMode::Edit
            } else {
                self.editor_mode
            };

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(t.bg_canvas)
            .child(self.render_tabs_bar(cx))
            .child(self.render_breadcrumb_bar(&active_rel, note_kind, frontmatter.is_some(), cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(
                        effective_mode == EditorMode::Edit || effective_mode == EditorMode::Dual,
                        |el| {
                            el.child(self.render_editor_pane(
                                active_idx,
                                frontmatter,
                                effective_mode == EditorMode::Dual,
                                cx,
                            ))
                        },
                    )
                    .when(
                        effective_mode == EditorMode::View || effective_mode == EditorMode::Dual,
                        |el| {
                            el.child(self.render_preview_pane(
                                note_kind,
                                frontmatter,
                                blocks,
                                raw_text,
                                image_paths,
                                effective_mode == EditorMode::View,
                                cx,
                            ))
                        },
                    ),
            )
            .into_any_element()
    }

    fn render_tabs_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let active_idx = self.active_tab;
        let active_rel = self.active_tab_ref().map(|tab| tab.rel_path.clone());
        let is_bookmarked = active_rel
            .as_deref()
            .is_some_and(|rel| self.vault.bookmarks.contains(rel));

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(36.0))
            .px(px(6.0))
            .bg(t.bg_sidebar)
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
                    .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                        let is_active = active_idx == Some(i);
                        let name = tab
                            .rel_path
                            .rsplit('/')
                            .next()
                            .unwrap_or(&tab.rel_path)
                            .to_string();
                        let dirty = tab.buffer.dirty;

                        div()
                            .id(SharedString::from(format!("tab-{}", i)))
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .px(px(10.0))
                            .py(px(4.5))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .text_xs()
                            .when(is_active, |el| {
                                el.bg(t.bg_canvas)
                                    .text_color(t.text_primary)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .font_weight(FontWeight::MEDIUM)
                            })
                            .when(!is_active, |el| {
                                el.text_color(t.text_muted)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.active_tab = Some(i);
                                this.input_focus = InputFocus::Editor;
                                if this.editor_mode != EditorMode::Edit {
                                    let vault = &this.vault;
                                    this.tabs[i].ensure_preview_cache(vault);
                                }
                                cx.notify();
                            }))
                            .when(dirty, |el| {
                                el.child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded(px(99.0))
                                        .bg(t.tag_important),
                                )
                            })
                            .child(div().whitespace_nowrap().child(name))
                            .child(
                                div()
                                    .id(SharedString::from(format!("tab-close-{}", i)))
                                    .px(px(2.0))
                                    .text_color(t.text_muted)
                                    .hover(|s| s.text_color(t.tag_emergency))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.close_tab(i);
                                        cx.notify();
                                    }))
                                    .child("×"),
                            )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .when_some(active_rel, |el, rel| {
                        el.child(
                            div()
                                .id("tab-bookmark-btn")
                                .px(px(6.0))
                                .py(px(3.0))
                                .rounded(px(5.0))
                                .hover(|s| s.bg(t.bg_hover))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(if is_bookmarked {
                                    t.tag_important
                                } else {
                                    t.text_muted
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let added = this.vault.toggle_bookmark(&rel);
                                    this.notify_toast(
                                        if added {
                                            format!("Bookmarked {}", rel)
                                        } else {
                                            format!("Removed bookmark {}", rel)
                                        },
                                        cx,
                                    );
                                    cx.notify();
                                }))
                                .child(if is_bookmarked { "★" } else { "☆" }),
                        )
                    })
                    .child(
                        div()
                            .id("paste-img-btn")
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.text_muted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.paste_image_explicit(cx);
                                cx.notify();
                            }))
                            .child("Paste Img"),
                    )
                    .child(
                        div()
                            .id("save-note-btn")
                            .px(px(9.0))
                            .py(px(3.0))
                            .rounded(px(5.0))
                            .bg(t.accent_soft)
                            .hover(|s| s.bg(t.bg_selected))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.accent_primary)
                            .font_weight(FontWeight::MEDIUM)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_active_note(cx);
                                cx.notify();
                            }))
                            .child("Save"),
                    ),
            )
    }

    fn render_breadcrumb_bar(
        &self,
        rel_path: &str,
        kind: NoteKind,
        has_yaml: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let breadcrumb = rel_path.replace('/', "  ›  ");

        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(26.0))
            .px(px(14.0))
            .bg(t.bg_canvas)
            .border_b_1()
            .border_color(t.border_subtle)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w_0()
                    .child(
                        div()
                            .text_xs()
                            .text_color(t.text_muted)
                            .truncate()
                            .whitespace_nowrap()
                            .child(breadcrumb),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .when(has_yaml, |el| {
                        el.child(
                            div()
                                .id("bc-toggle-yaml")
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(t.bg_hover))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(t.text_muted)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.yaml_collapsed = !this.yaml_collapsed;
                                    cx.notify();
                                }))
                                .child(if self.yaml_collapsed {
                                    "▸ Show Properties"
                                } else {
                                    "▾ Properties"
                                }),
                        )
                    })
                    .child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(t.bg_elevated)
                            .text_size(px(10.0))
                            .text_color(t.text_muted)
                            .child(kind.label()),
                    ),
            )
    }

    fn render_editor_pane(
        &self,
        tab_idx: usize,
        frontmatter: Option<&ParsedFrontmatter>,
        has_right_border: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let tab = &self.tabs[tab_idx];
        let total_lines = tab.buffer.lines.len();
        let scroll_handle = tab.scroll_handle.clone();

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
                    cx.notify();
                }),
            )
            .when_some(frontmatter, |el, fm| {
                el.when(!self.yaml_collapsed, |inner| {
                    inner.child(
                        div()
                            .px(px(14.0))
                            .pt(px(10.0))
                            .pb(px(6.0))
                            .child(self.render_yaml_card(fm, cx)),
                    )
                })
            })
            .child(
                // Virtualized O(visible_lines) editor line list — smoothly handles 50,000+ lines!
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
                                LineSyntaxKind::CodeFence | LineSyntaxKind::CodeBody => {
                                    t.syntax_code
                                }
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
                                let chars: Vec<char> = line.chars().collect();
                                let col = buf.col.min(chars.len());
                                let before: String = chars[..col].iter().collect();
                                if buf.vim_enabled && buf.mode != VimMode::Insert {
                                    let under = chars.get(col).copied().unwrap_or(' ');
                                    let after: String = if col < chars.len() {
                                        chars[col + 1..].iter().collect()
                                    } else {
                                        String::new()
                                    };
                                    div()
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .when(is_heading, |d| d.font_weight(FontWeight::BOLD))
                                        .child(div().text_color(t.text_primary).child(before))
                                        .child(
                                            div()
                                                .bg(cursor_color)
                                                .text_color(rgb(0x0d1016))
                                                .font_weight(FontWeight::BOLD)
                                                .child(under.to_string()),
                                        )
                                        .child(div().text_color(t.text_primary).child(after))
                                        .into_any_element()
                                } else {
                                    let after: String = chars[col..].iter().collect();
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_1()
                                        .min_w_0()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .when(is_heading, |d| d.font_weight(FontWeight::BOLD))
                                        .child(div().text_color(t.text_primary).child(before))
                                        .child(div().w(px(2.0)).h(px(16.0)).bg(cursor_color))
                                        .child(div().text_color(t.text_primary).child(after))
                                        .into_any_element()
                                }
                            } else {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_color(base_text_color)
                                    .when(is_heading, |d| d.font_weight(FontWeight::BOLD))
                                    .when(syntax == LineSyntaxKind::BlockQuote, |d| d.italic())
                                    .child(if line.is_empty() {
                                        " ".to_string()
                                    } else {
                                        line.clone()
                                    })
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
                                    .px(px(10.0))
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
                .flex_1()
                .size_full()
                .py(px(8.0)),
            )
    }

    fn render_yaml_card(&self, fm: &ParsedFrontmatter, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .p(px(12.0))
            .rounded(px(8.0))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_subtle)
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
                            .child("PROPERTIES (YAML)"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("toggle-raw-yaml")
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(t.accent_primary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_raw_yaml = !this.show_raw_yaml;
                                        cx.notify();
                                    }))
                                    .child(if self.show_raw_yaml {
                                        "Structured"
                                    } else {
                                        "Raw YAML"
                                    }),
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
                                        cx.notify();
                                    }))
                                    .child("Hide"),
                            ),
                    ),
            )
            .when_some(fm.error.clone(), |el, err| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(t.tag_emergency)
                        .child(format!("YAML parse warning: {}", err)),
                )
            })
            .when(self.show_raw_yaml, |el| {
                el.child(
                    div()
                        .p(px(8.0))
                        .rounded(px(5.0))
                        .bg(t.bg_code)
                        .font_family("monospace")
                        .text_xs()
                        .text_color(t.text_secondary)
                        .child(fm.raw.clone()),
                )
            })
            .when(!self.show_raw_yaml, |el| {
                el.children(fm.fields.iter().enumerate().map(|(fi, field)| {
                    let key = field.key.clone();
                    let is_tags_field =
                        key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag");
                    let val_el: AnyElement = match &field.value {
                        YamlDisplayValue::Scalar(s) => div()
                            .text_xs()
                            .text_color(t.text_primary)
                            .child(s.clone())
                            .into_any_element(),
                        YamlDisplayValue::List(items) => div()
                            .flex()
                            .flex_wrap()
                            .gap(px(4.0))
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
                                    .px(px(7.0))
                                    .py(px(1.5))
                                    .rounded(px(99.0))
                                    .bg(t.soft_bg(c))
                                    .text_color(c)
                                    .text_xs()
                                    .when(is_tags_field, |d| {
                                        d.cursor_pointer()
                                            .hover(|s| s.border_color(c))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_tag_in_sidebar(&clean_tag);
                                                cx.notify();
                                            }))
                                    })
                                    .child(label)
                            }))
                            .into_any_element(),
                    };

                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(88.0))
                                .text_xs()
                                .text_color(t.text_muted)
                                .child(format!("{}:", key)),
                        )
                        .child(val_el)
                }))
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn render_preview_pane(
        &self,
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

        let inner = div()
            .flex()
            .flex_col()
            .w_full()
            .when(centered_reading, |el| el.max_w(px(780.0)).mx_auto())
            .gap(px(12.0))
            .when_some(frontmatter, |el, fm| {
                el.when(
                    self.editor_mode == EditorMode::View && !self.yaml_collapsed,
                    |inner| inner.child(self.render_yaml_card(fm, cx)),
                )
            })
            .when(kind == NoteKind::PlainText, |el| {
                let preview: String = raw_text.chars().take(24_000).collect();
                el.child(
                    div()
                        .p(px(16.0))
                        .rounded(px(8.0))
                        .bg(t.bg_code)
                        .border_1()
                        .border_color(t.border_subtle)
                        .font_family("monospace")
                        .text_sm()
                        .text_color(t.text_primary)
                        .child(preview),
                )
            })
            .when(kind == NoteKind::Markdown, |el| {
                el.children(capped_blocks.iter().enumerate().map(|(bi, block)| {
                    self.render_md_block(bi, block, image_paths, cx)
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
            .bg(t.bg_canvas)
            .px(px(if centered_reading { 32.0 } else { 24.0 }))
            .py(px(22.0))
            .child(inner)
    }

    fn render_md_block(
        &self,
        block_idx: usize,
        block: &MdBlock,
        image_paths: &HashMap<String, Option<PathBuf>>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = self.theme;

        match block {
            MdBlock::Heading { level, text } => {
                let mut d = div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_primary)
                    .pt(px(if *level <= 2 { 10.0 } else { 5.0 }));
                d = match level {
                    1 => d
                        .text_2xl()
                        .pb(px(6.0))
                        .border_b_1()
                        .border_color(t.border_subtle),
                    2 => d
                        .text_xl()
                        .pb(px(3.0))
                        .border_b_1()
                        .border_color(t.border_subtle),
                    3 => d.text_lg(),
                    _ => d.text_base(),
                };
                d.child(text.clone()).into_any_element()
            }
            MdBlock::Paragraph(inlines) => {
                self.render_inlines(block_idx, inlines, cx).into_any_element()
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
                        .px(px(4.0))
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .text_sm()
                        .text_color(if *is_checked {
                            t.success
                        } else {
                            t.text_muted
                        })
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
                        .child(if *is_checked { "☑" } else { "☐" })
                        .into_any_element()
                } else if let Some(num) = ordered {
                    div()
                        .text_sm()
                        .text_color(t.text_muted)
                        .child(format!("{}.", num))
                        .into_any_element()
                } else {
                    div()
                        .text_sm()
                        .text_color(t.accent_primary)
                        .child("•")
                        .into_any_element()
                };

                div()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .pl(indent)
                    .child(marker)
                    .child(
                        div()
                            .flex_1()
                            .when(checked == &Some(true), |d| d.line_through())
                            .child(self.render_inlines(block_idx, inlines, cx)),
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
                    .rounded(px(8.0))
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
                            .py(px(5.0))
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
                                    .px(px(7.0))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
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
                                    .child("Copy"),
                            ),
                    )
                    .child(
                        div()
                            .p(px(12.0))
                            .font_family("monospace")
                            .text_xs()
                            .text_color(t.text_primary)
                            .child(code_trimmed),
                    )
                    .into_any_element()
            }
            MdBlock::BlockQuote(text) => div()
                .pl(px(14.0))
                .pr(px(12.0))
                .py(px(8.0))
                .border_l_2()
                .border_color(t.accent_primary)
                .bg(t.bg_elevated)
                .rounded_r(px(6.0))
                .text_sm()
                .italic()
                .text_color(t.text_secondary)
                .child(text.clone())
                .into_any_element(),
            MdBlock::Table { headers, rows } => div()
                .flex()
                .flex_col()
                .w_full()
                .rounded(px(8.0))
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
                            .children(headers.iter().map(|h| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(10.0))
                                    .py(px(6.0))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(h.clone())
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
                        .children(row.iter().map(|cell| {
                            div()
                                .flex_1()
                                .min_w_0()
                                .px(px(10.0))
                                .py(px(5.5))
                                .text_xs()
                                .text_color(t.text_secondary)
                                .child(cell.clone())
                        }))
                }))
                .into_any_element(),
            MdBlock::Image { alt, path } => {
                // O(1) cached path lookup — zero filesystem syscalls during render!
                if let Some(Some(resolved)) = image_paths.get(path) {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .p(px(8.0))
                        .rounded(px(8.0))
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
                        .p(px(10.0))
                        .rounded(px(6.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_subtle)
                        .text_xs()
                        .text_color(t.text_muted)
                        .child(format!("🖼 Image not found locally: {} ({})", path, alt))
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

    fn render_inlines(
        &self,
        block_idx: usize,
        inlines: &[MdInline],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(3.0))
            .text_sm()
            .text_color(t.text_secondary)
            .children(inlines.iter().enumerate().map(|(ii, inline)| match inline {
                MdInline::Text(s) => div().child(s.clone()).into_any_element(),
                MdInline::Strong(s) => div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text_primary)
                    .child(s.clone())
                    .into_any_element(),
                MdInline::Emphasis(s) => div()
                    .italic()
                    .text_color(t.text_primary)
                    .child(s.clone())
                    .into_any_element(),
                MdInline::Strikethrough(s) => div()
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
                MdInline::Link { text, .. } => div()
                    .text_color(t.accent_primary)
                    .underline()
                    .child(text.clone())
                    .into_any_element(),
                MdInline::WikiLink { target, alias } => {
                    let tgt = target.clone();
                    div()
                        .id(SharedString::from(format!("wikilink-{}-{}", block_idx, ii)))
                        .px(px(5.0))
                        .py(px(0.5))
                        .rounded(px(4.0))
                        .bg(t.accent_soft)
                        .text_color(t.accent_primary)
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .hover(|s| s.bg(t.bg_selected))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_wikilink(&tgt, cx);
                            cx.notify();
                        }))
                        .child(format!("↗ {}", alias))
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
    }
}
