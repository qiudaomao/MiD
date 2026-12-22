use crate::ui::{InputFocus, MiDWorkspace, SidebarRow, SidebarTab};
use crate::vault::NoteKind;
use gpui::prelude::FluentBuilder;
use gpui::*;

impl MiDWorkspace {
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let filter_focused = self.input_focus == InputFocus::SidebarFilter;

        div()
            .flex()
            .flex_col()
            .w(px(256.0))
            .h_full()
            .bg(t.bg_sidebar)
            .border_r_1()
            .border_color(t.border_subtle)
            .child(
                // Sidebar header: tabs + quick new note buttons
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(7.0))
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .child(self.sidebar_tab_btn("Files", SidebarTab::Files, cx))
                            .child(self.sidebar_tab_btn("Tags", SidebarTab::Tags, cx))
                            .child(self.sidebar_tab_btn("★ Marks", SidebarTab::Bookmarks, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .id("new-md-btn")
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_new_note("md");
                                        cx.notify();
                                    }))
                                    .child("+md"),
                            )
                            .child(
                                div()
                                    .id("new-txt-btn")
                                    .px(px(5.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_new_note("txt");
                                        cx.notify();
                                    }))
                                    .child("+txt"),
                            ),
                    ),
            )
            .when_some(self.new_note_ext, |el, ext| {
                let prompt = if self.new_note_input.is_empty() {
                    format!("folder/name.{} (Enter)", ext)
                } else {
                    format!("{}▏", self.new_note_input)
                };
                el.child(
                    div()
                        .px(px(8.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(t.border_subtle)
                        .bg(t.bg_elevated)
                        .child(
                            div()
                                .id("new-note-input")
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .bg(t.bg_input)
                                .border_1()
                                .border_color(t.accent_primary)
                                .text_xs()
                                .text_color(if self.new_note_input.is_empty() {
                                    t.text_muted
                                } else {
                                    t.text_primary
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.input_focus = InputFocus::NewNoteName;
                                    cx.notify();
                                }))
                                .child(prompt),
                        ),
                )
            })
            .when(self.sidebar_tab == SidebarTab::Files && !self.vault_loading, |el| {
                let filter_display = if self.sidebar_filter.is_empty() {
                    if filter_focused {
                        "▏ Filter files...".to_string()
                    } else {
                        "Filter files...".to_string()
                    }
                } else if filter_focused {
                    format!("{}▏", self.sidebar_filter)
                } else {
                    self.sidebar_filter.clone()
                };

                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(8.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(t.border_subtle)
                        .child(
                            div()
                                .id("sidebar-filter-input")
                                .flex()
                                .items_center()
                                .justify_between()
                                .flex_1()
                                .min_w_0()
                                .px(px(7.0))
                                .py(px(3.5))
                                .rounded(px(5.0))
                                .bg(t.bg_input)
                                .border_1()
                                .border_color(if filter_focused {
                                    t.accent_primary
                                } else {
                                    t.border_subtle
                                })
                                .cursor_text()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.input_focus = InputFocus::SidebarFilter;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(if self.sidebar_filter.is_empty() {
                                            t.text_muted
                                        } else {
                                            t.text_primary
                                        })
                                        .child(filter_display),
                                )
                                .when(!self.sidebar_filter.is_empty(), |inner| {
                                    inner.child(
                                        div()
                                            .id("sidebar-filter-clear")
                                            .pl(px(4.0))
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .hover(|s| s.text_color(t.text_primary))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.sidebar_filter.clear();
                                                this.rebuild_sidebar_rows();
                                                cx.notify();
                                            }))
                                            .child("×"),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .id("expand-all-btn")
                                .px(px(4.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(t.text_muted)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.expand_all_folders();
                                    cx.notify();
                                }))
                                .child("⊞"),
                        )
                        .child(
                            div()
                                .id("collapse-all-btn")
                                .px(px(4.0))
                                .py(px(3.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(t.text_muted)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.collapse_all_folders();
                                    cx.notify();
                                }))
                                .child("⊟"),
                        ),
                )
            })
            .child(
                // Sidebar main body
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(if self.vault_loading {
                        div()
                            .p(px(14.0))
                            .text_xs()
                            .text_color(t.accent_primary)
                            .child("Scanning vault folders in background...")
                            .into_any_element()
                    } else {
                        match self.sidebar_tab {
                            SidebarTab::Files => self.render_files_tree(cx).into_any_element(),
                            SidebarTab::Tags => self.render_tags_list(cx).into_any_element(),
                            SidebarTab::Bookmarks => {
                                self.render_bookmarks_list(cx).into_any_element()
                            }
                        }
                    }),
            )
    }

    fn sidebar_tab_btn(
        &self,
        label: &'static str,
        tab: SidebarTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let active = self.sidebar_tab == tab;
        div()
            .id(SharedString::from(format!("sbtab-{}", label)))
            .px(px(7.0))
            .py(px(3.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_xs()
            .when(active, |el| {
                el.bg(t.accent_soft)
                    .text_color(t.accent_primary)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| {
                el.text_color(t.text_muted)
                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sidebar_tab = tab;
                cx.notify();
            }))
            .child(label)
    }

    /// Virtualized O(visible_rows) file tree using GPUI's `uniform_list`.
    /// Handles 10,000+ notes smoothly with zero truncation cap!
    fn render_files_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let row_count = self.sidebar_rows.len();

        if row_count == 0 {
            let empty_msg = if !self.sidebar_filter.is_empty() {
                format!("No notes matching \"{}\"", self.sidebar_filter)
            } else {
                "Vault has no .md or .txt notes yet. Click +md to create one.".to_string()
            };
            return div()
                .p(px(14.0))
                .text_xs()
                .text_color(t.text_muted)
                .child(empty_msg)
                .into_any_element();
        }

        uniform_list(
            "sidebar-files-list",
            row_count,
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                let t = this.theme;
                let active_rel = this.active_tab_ref().map(|tab| tab.rel_path.as_str());
                let mut items = Vec::with_capacity(range.len());

                for idx in range {
                    let Some(row) = this.sidebar_rows.get(idx) else {
                        continue;
                    };
                    let el: AnyElement = match row {
                        SidebarRow::Folder {
                            name,
                            rel_path,
                            depth,
                            collapsed,
                            file_count,
                        } => {
                            let rel = rel_path.clone();
                            let arrow = if *collapsed { "▸" } else { "▾" };
                            let name = name.clone();
                            let count = *file_count;
                            let pad_left = px(8.0 + *depth as f32 * 13.0);

                            div()
                                .id(SharedString::from(format!("dir-{}", idx)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(26.0))
                                .w_full()
                                .pl(pad_left)
                                .pr(px(8.0))
                                .rounded(px(5.0))
                                .hover(|s| s.bg(t.bg_hover))
                                .cursor_pointer()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_secondary)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_folder_collapsed(&rel);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .flex_1()
                                        .min_w_0()
                                        .child(div().text_color(t.text_muted).child(arrow))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .whitespace_nowrap()
                                                .child(name),
                                        ),
                                )
                                .child(
                                    div()
                                        .pl(px(6.0))
                                        .text_size(px(10.0))
                                        .text_color(t.text_muted)
                                        .child(format!("{}", count)),
                                )
                                .into_any_element()
                        }
                        SidebarRow::File {
                            rel_path,
                            file_name,
                            kind,
                            depth,
                        } => {
                            let is_active = active_rel == Some(rel_path.as_str());
                            let is_bookmarked = this.vault.bookmarks.contains(rel_path);
                            let rel_open = rel_path.clone();
                            let rel_star = rel_path.clone();
                            let fname = file_name.clone();
                            let pad_left = px(10.0 + *depth as f32 * 13.0);
                            let (icon, icon_color) = match kind {
                                NoteKind::Markdown => ("▪", t.accent_primary),
                                NoteKind::PlainText => ("▫", t.tag_easy),
                            };

                            div()
                                .id(SharedString::from(format!("file-{}", idx)))
                                .relative()
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(26.0))
                                .w_full()
                                .pl(pad_left)
                                .pr(px(6.0))
                                .rounded(px(5.0))
                                .cursor_pointer()
                                .when(is_active, |el| {
                                    el.bg(t.bg_selected)
                                        .text_color(t.text_primary)
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(0.0))
                                                .top(px(4.0))
                                                .bottom(px(4.0))
                                                .w(px(2.5))
                                                .rounded_r(px(2.0))
                                                .bg(t.accent_primary),
                                        )
                                })
                                .when(!is_active, |el| {
                                    el.text_color(t.text_secondary)
                                        .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note(&rel_open, None);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .child(div().text_color(icon_color).child(icon))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .whitespace_nowrap()
                                                .child(fname),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("star-{}", idx)))
                                        .pl(px(4.0))
                                        .pr(px(2.0))
                                        .text_xs()
                                        .text_color(if is_bookmarked {
                                            t.tag_important
                                        } else {
                                            t.border_strong
                                        })
                                        .hover(|s| s.text_color(t.tag_important))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            let added = this.vault.toggle_bookmark(&rel_star);
                                            this.notify_toast(
                                                if added {
                                                    format!("Bookmarked {}", rel_star)
                                                } else {
                                                    format!("Unbookmarked {}", rel_star)
                                                },
                                                cx,
                                            );
                                            cx.notify();
                                        }))
                                        .child(if is_bookmarked { "★" } else { "☆" }),
                                )
                                .into_any_element()
                        }
                    };
                    items.push(el);
                }

                items
            }),
        )
        .track_scroll(self.sidebar_scroll_handle.clone())
        .flex_1()
        .size_full()
        .p(px(6.0))
        .into_any_element()
    }

    fn render_tags_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let tags: Vec<(String, Vec<String>)> = self
            .vault
            .tags
            .iter()
            .take(300)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        if tags.is_empty() {
            let msg = if let Some((done, total)) = self.index_progress {
                format!("Indexing tags in background ({}/{})...", done, total)
            } else {
                "No tags found. Add #tags or YAML frontmatter tags to notes.".to_string()
            };
            return div()
                .p(px(14.0))
                .text_xs()
                .text_color(t.text_muted)
                .child(msg)
                .into_any_element();
        }

        let mut list = div()
            .id("sidebar-tags-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(6.0))
            .gap(px(3.0));

        if let Some((done, total)) = self.index_progress {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(5.0))
                    .bg(t.accent_soft)
                    .text_xs()
                    .text_color(t.accent_primary)
                    .child(format!("Indexing tags ({}/{})...", done, total)),
            );
        }

        for (tag, files) in tags {
            let selected = self.selected_tag.as_deref() == Some(tag.as_str());
            let tag_click = tag.clone();
            let count = files.len();
            let tag_col = t.tag_color(&tag);

            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .id(SharedString::from(format!("tag-row-{}", tag)))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .text_xs()
                            .when(selected, |el| {
                                el.bg(t.soft_bg(tag_col))
                                    .text_color(tag_col)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!selected, |el| {
                                el.text_color(t.text_secondary)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.selected_tag.as_deref() == Some(tag_click.as_str()) {
                                    this.selected_tag = None;
                                } else {
                                    this.selected_tag = Some(tag_click.clone());
                                }
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded(px(99.0))
                                            .bg(tag_col),
                                    )
                                    .child(
                                        div()
                                            .truncate()
                                            .whitespace_nowrap()
                                            .child(format!("#{}", tag)),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(5.0))
                                    .rounded(px(99.0))
                                    .bg(t.bg_elevated)
                                    .text_color(t.text_muted)
                                    .child(format!("{}", count)),
                            ),
                    )
                    .when(selected, |el| {
                        el.children(files.into_iter().take(80).map(|rel| {
                            let rel_open = rel.clone();
                            div()
                                .id(SharedString::from(format!("tag-file-{}-{}", tag, rel)))
                                .pl(px(20.0))
                                .pr(px(8.0))
                                .py(px(3.5))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(t.text_muted)
                                .truncate()
                                .whitespace_nowrap()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note(&rel_open, None);
                                    cx.notify();
                                }))
                                .child(rel)
                        }))
                    }),
            );
        }

        list.into_any_element()
    }

    fn render_bookmarks_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let marks: Vec<String> = self.vault.bookmarks.iter().cloned().collect();

        if marks.is_empty() {
            return div()
                .p(px(14.0))
                .text_xs()
                .text_color(t.text_muted)
                .child("No bookmarks yet. Click ☆ next to any file or press Cmd/Ctrl+D.")
                .into_any_element();
        }

        div()
            .id("sidebar-bookmarks-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(6.0))
            .gap(px(3.0))
            .children(marks.into_iter().map(|rel| {
                let rel_open = rel.clone();
                let rel_rm = rel.clone();
                let (parent, name) = match rel.rsplit_once('/') {
                    Some((p, n)) => (Some(p.to_string()), n.to_string()),
                    None => (None, rel.clone()),
                };
                div()
                    .id(SharedString::from(format!("bm-{}", rel)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(8.0))
                    .py(px(5.0))
                    .rounded(px(6.0))
                    .hover(|s| s.bg(t.bg_hover))
                    .cursor_pointer()
                    .text_xs()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_note(&rel_open, None);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .flex_1()
                            .min_w_0()
                            .child(div().text_color(t.tag_important).child("★"))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .whitespace_nowrap()
                                            .text_color(t.text_primary)
                                            .child(name),
                                    )
                                    .when_some(parent, |el, p| {
                                        el.child(
                                            div()
                                                .truncate()
                                                .whitespace_nowrap()
                                                .text_size(px(10.0))
                                                .text_color(t.text_muted)
                                                .child(p),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("bm-rm-{}", rel)))
                            .px(px(4.0))
                            .text_color(t.text_muted)
                            .hover(|s| s.text_color(t.tag_emergency))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.vault.toggle_bookmark(&rel_rm);
                                cx.notify();
                            }))
                            .child("×"),
                    )
            }))
            .into_any_element()
    }
}
