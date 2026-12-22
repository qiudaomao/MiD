use crate::icons::{Icon, icon};
use crate::ui::{InputFocus, MiDWorkspace, track_ime_bounds};
use crate::vault::NoteKind;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::HashSet;

impl MiDWorkspace {
    /// Detailed Content Search Popup Modal (like Goto Anywhere, with split file hits + live line preview!)
    pub fn render_search_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let total_matches: usize = self.search_hits.iter().map(|h| h.matches.len()).sum();
        let focused = self.input_focus == InputFocus::GlobalSearch;

        let preview_note = self
            .search_selected_file
            .as_deref()
            .and_then(|rel| self.vault.note(rel));

        // Collect matched line numbers for the currently selected file to highlight in preview
        let matched_lines: HashSet<usize> = self
            .search_selected_file
            .as_deref()
            .and_then(|rel| self.search_hits.iter().find(|h| h.rel_path == rel))
            .map(|h| h.matches.iter().map(|m| m.line_number).collect())
            .unwrap_or_default();

        div()
            .id("search-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(54.0))
            .px(px(28.0))
            .pb(px(28.0))
            .bg(rgba(0x00000072))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_global_search();
                cx.notify();
            }))
            .child(
                div()
                    .id("search-modal")
                    .flex()
                    .flex_col()
                    .w(px(920.0))
                    .max_w_full()
                    .h(px(580.0))
                    .rounded(px(12.0))
                    .bg(t.bg_canvas)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .child(
                        // Search header bar (rounded top corners)
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_shrink_0()
                            .gap(px(10.0))
                            .px(px(14.0))
                            .py(px(10.0))
                            .rounded_t(px(11.0))
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .id("global-search-input")
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .flex_1()
                                    .min_w_0()
                                    .px(px(11.0))
                                    .py(px(6.5))
                                    .rounded(px(7.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(if focused {
                                        t.accent_primary
                                    } else {
                                        t.border_subtle
                                    })
                                    .cursor_text()
                                    .when(focused, |d| {
                                        d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.input_focus = InputFocus::GlobalSearch;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .flex_1()
                                            .min_w_0()
                                            .child(icon(Icon::Search, px(14.5), t.accent_primary))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .text_sm()
                                                    .child(self.search_query.render_content(
                                                        self.tr("search.placeholder"),
                                                        focused,
                                                        t,
                                                        px(15.0),
                                                    )),
                                            ),
                                    )
                                    .when(!self.search_query.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .id("global-search-clear")
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .w(px(18.0))
                                                .h(px(18.0))
                                                .rounded(px(4.0))
                                                .hover(|s| s.bg(t.bg_hover))
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.search_query.clear();
                                                    this.run_global_search(false, cx);
                                                    cx.notify();
                                                }))
                                                .child(icon(Icon::Close, px(12.0), t.text_muted)),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_shrink_0()
                                    .gap(px(5.0))
                                    .child(self.search_opt_btn(
                                        "Aa",
                                        self.search_opts.case_sensitive,
                                        |this| {
                                            this.search_opts.case_sensitive =
                                                !this.search_opts.case_sensitive
                                        },
                                        cx,
                                    ))
                                    .child(self.search_opt_btn(
                                        ".*",
                                        self.search_opts.use_regex,
                                        |this| {
                                            this.search_opts.use_regex = !this.search_opts.use_regex
                                        },
                                        cx,
                                    ))
                                    .child(self.search_opt_btn(
                                        "YAML",
                                        self.search_opts.yaml_only,
                                        |this| {
                                            this.search_opts.yaml_only = !this.search_opts.yaml_only
                                        },
                                        cx,
                                    ))
                                    .child(self.search_opt_btn(
                                        ".txt",
                                        self.search_opts.include_txt,
                                        |this| {
                                            this.search_opts.include_txt =
                                                !this.search_opts.include_txt
                                        },
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .id("search-close-esc")
                                            .ml(px(4.0))
                                            .px(px(6.0))
                                            .py(px(3.0))
                                            .rounded(px(5.0))
                                            .bg(t.bg_canvas)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .hover(|s| s.bg(t.bg_hover))
                                            .cursor_pointer()
                                            .text_size(px(10.5))
                                            .text_color(t.text_muted)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_global_search();
                                                cx.notify();
                                            }))
                                            .child("ESC"),
                                    ),
                            ),
                    )
                    .when_some(self.search_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(16.0))
                                .py(px(6.0))
                                .bg(t.soft_bg(t.tag_emergency))
                                .text_xs()
                                .text_color(t.tag_emergency)
                                .child(err),
                        )
                    })
                    .child(
                        // Split results + live line-numbered preview
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(
                                // Left: Grouped match list
                                div()
                                    .id("search-hits-scroll")
                                    .flex()
                                    .flex_col()
                                    .w(px(380.0))
                                    .flex_shrink_0()
                                    .h_full()
                                    .overflow_y_scroll()
                                    .p(px(10.0))
                                    .gap(px(7.0))
                                    .border_r_1()
                                    .border_color(t.border_subtle)
                            .when(self.search_query.is_empty(), |el| {
                                el.child(
                                    div()
                                        .p(px(14.0))
                                        .rounded(px(8.0))
                                        .bg(t.bg_elevated)
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child(self.tr("search.empty_prompt")),
                                )
                            })
                            .when(
                                !self.search_query.is_empty()
                                    && !self.search_loading
                                    && self.search_hits.is_empty(),
                                |el| {
                                    el.child(
                                        div()
                                            .p(px(14.0))
                                            .rounded(px(8.0))
                                            .bg(t.bg_elevated)
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child(self.tr("search.no_matches")),
                                    )
                                },
                            )
                            .children(self.search_hits.iter().enumerate().map(|(fi, hit)| {
                                let is_sel = self.search_selected_file.as_deref()
                                    == Some(hit.rel_path.as_str());
                                let kind_badge = match hit.kind {
                                    NoteKind::Markdown => ".md",
                                    NoteKind::PlainText => ".txt",
                                    NoteKind::Todo => ".todo.md",
                                };

                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .p(px(8.0))
                                    .rounded(px(8.0))
                                    .bg(if is_sel { t.bg_selected } else { t.bg_elevated })
                                    .border_1()
                                    .border_color(if is_sel {
                                        t.accent_primary
                                    } else {
                                        t.border_subtle
                                    })
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("sh-file-{}", fi)))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.select_search_hit(fi);
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .child(hit.rel_path.clone()),
                                            )
                                            .child(
                                                div()
                                                    .px(px(6.0))
                                                    .py(px(1.0))
                                                    .rounded(px(99.0))
                                                    .bg(t.bg_sidebar)
                                                    .text_size(px(10.0))
                                                    .text_color(t.text_muted)
                                                    .child(format!(
                                                        "{} · {}",
                                                        kind_badge,
                                                        hit.matches.len()
                                                    )),
                                            ),
                                    )
                                    .children(hit.matches.iter().take(6).enumerate().map(
                                        |(mi, m)| {
                                            let rel_jump = hit.rel_path.clone();
                                            let line_num = m.line_number;
                                            let highlighted = self.render_highlighted_snippet(
                                                &m.line_text,
                                                m.match_range,
                                            );
                                            div()
                                                .id(SharedString::from(format!(
                                                    "sh-m-{}-{}",
                                                    fi, mi
                                                )))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .px(px(6.0))
                                                .py(px(3.0))
                                                .rounded(px(4.0))
                                                .hover(|s| s.bg(t.bg_hover))
                                                .cursor_pointer()
                                                .text_xs()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_note(&rel_jump, Some(line_num));
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .w(px(34.0))
                                                        .font_family("monospace")
                                                        .text_color(t.accent_primary)
                                                        .child(format!("L{}", line_num)),
                                                )
                                                .child(highlighted)
                                        },
                                    ))
                            })),
                    )
                    .child(
                        // Right: Line-numbered preview with highlighted match lines
                        div()
                            .id("search-preview-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .overflow_y_scroll()
                            .p(px(18.0))
                            .gap(px(10.0))
                            .when_some(preview_note, |el, note| {
                                let open_rel = note.rel_path.clone();
                                let preview_lines: Vec<(usize, String)> = note
                                    .content
                                    .lines()
                                    .take(220)
                                    .enumerate()
                                    .map(|(i, l)| (i + 1, l.to_string()))
                                    .collect();
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .pb(px(8.0))
                                        .border_b_1()
                                        .border_color(t.border_subtle)
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(t.text_primary)
                                                .child(note.rel_path.clone()),
                                        )
                                        .child(
                                            div()
                                                .id("search-open-note-btn")
                                                .px(px(10.0))
                                                .py(px(4.0))
                                                .rounded(px(6.0))
                                                .bg(t.accent_primary)
                                                .text_color(rgb(0xffffff))
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_note(&open_rel, None);
                                                    cx.notify();
                                                }))
                                                .child(self.tr("search.open_in_editor")),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .font_family("monospace")
                                        .text_xs()
                                        .children(preview_lines.into_iter().map(|(ln, text)| {
                                            let is_hit = matched_lines.contains(&ln);
                                            let rel_jump = note.rel_path.clone();
                                            div()
                                                .id(SharedString::from(format!("sp-ln-{}", ln)))
                                                .flex()
                                                .gap(px(10.0))
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(4.0))
                                                .cursor_pointer()
                                                .when(is_hit, |d| d.bg(t.match_highlight_bg))
                                                .hover(|s| s.bg(t.bg_hover))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.open_note(&rel_jump, Some(ln));
                                                    cx.notify();
                                                }))
                                                .child(
                                                    div()
                                                        .w(px(34.0))
                                                        .text_color(if is_hit {
                                                            t.match_highlight_fg
                                                        } else {
                                                            t.text_muted
                                                        })
                                                        .child(format!("{:>3}", ln)),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .text_color(if is_hit {
                                                            t.text_primary
                                                        } else {
                                                            t.text_secondary
                                                        })
                                                        .child(if text.is_empty() {
                                                            " ".to_string()
                                                        } else {
                                                            text
                                                        }),
                                                )
                                        })),
                                )
                            })
                            .when(preview_note.is_none(), |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child(self.tr("search.preview_hint")),
                                )
                            }),
                    ),
                    )
                    .child(
                        // Modal footer (rounded bottom corners)
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_shrink_0()
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded_b(px(11.0))
                            .bg(t.bg_elevated)
                            .border_t_1()
                            .border_color(t.border_subtle)
                            .text_size(px(10.5))
                            .text_color(t.text_muted)
                            .child(if self.search_loading {
                                self.tr("search.searching").to_string()
                            } else {
                                format!(
                                    "{} {} · {} {}",
                                    total_matches,
                                    self.tr("search.hits"),
                                    self.search_hits.len(),
                                    self.tr("search.files")
                                )
                            })
                            .child(self.tr("palette.footer_hint")),
                    ),
            )
    }

    fn render_highlighted_snippet(
        &self,
        line_text: &str,
        match_range: Option<(usize, usize)>,
    ) -> AnyElement {
        let t = self.theme;
        if let Some((start, end)) = match_range {
            if start < end
                && end <= line_text.len()
                && line_text.is_char_boundary(start)
                && line_text.is_char_boundary(end)
            {
                let before = line_text[..start].to_string();
                let hit = line_text[start..end].to_string();
                let after = line_text[end..].to_string();
                return div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(div().text_color(t.text_secondary).child(before))
                    .child(
                        div()
                            .px(px(2.0))
                            .rounded(px(3.0))
                            .bg(t.match_highlight_bg)
                            .text_color(t.match_highlight_fg)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(hit),
                    )
                    .child(div().text_color(t.text_secondary).child(after))
                    .into_any_element();
            }
        }
        div()
            .flex_1()
            .min_w_0()
            .truncate()
            .whitespace_nowrap()
            .text_color(t.text_secondary)
            .child(line_text.to_string())
            .into_any_element()
    }

    fn search_opt_btn(
        &self,
        label: &'static str,
        active: bool,
        toggle: fn(&mut MiDWorkspace),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        div()
            .id(SharedString::from(format!("sopt-{}", label)))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_xs()
            .when(active, |el| {
                el.bg(t.accent_soft)
                    .text_color(t.accent_primary)
                    .border_1()
                    .border_color(t.accent_primary)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| {
                el.bg(t.bg_elevated)
                    .text_color(t.text_muted)
                    .border_1()
                    .border_color(t.border_subtle)
                    .hover(|s| s.text_color(t.text_primary))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                toggle(this);
                this.run_global_search(false, cx);
                cx.notify();
            }))
            .child(label)
    }
}
