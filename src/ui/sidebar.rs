use crate::config::SyncMode;
use crate::icons::{Icon, icon};
use crate::theme::Theme;
use crate::ui::{InputFocus, MiDWorkspace, SidebarRow, SidebarTab, track_ime_bounds};
use crate::vault::NoteKind;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct DraggedSidebarFile {
    pub rel_paths: Vec<String>,
    pub label: String,
    pub kind: NoteKind,
}

struct DraggedFilePreview {
    label: String,
    kind: NoteKind,
    theme: Theme,
}

impl Render for DraggedFilePreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (ic, col) = match self.kind {
            NoteKind::Markdown => (Icon::FileText, t.accent_primary),
            NoteKind::PlainText => (Icon::FileCode, t.tag_easy),
            NoteKind::Todo => (Icon::Todos, t.success),
        };
        div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .px(px(10.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(t.bg_canvas)
            .border_1()
            .border_color(t.accent_primary)
            .shadow_md()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text_primary)
            .opacity(0.92)
            .child(icon(ic, px(13.0), col))
            .child(self.label.clone())
    }
}

fn drag_would_change_folder(dragged: &DraggedSidebarFile, dest: Option<&str>) -> bool {
    dragged
        .rel_paths
        .iter()
        .any(|p| parent_folder_of(p) != dest)
}

fn parent_folder_of(rel_path: &str) -> Option<&str> {
    rel_path.rsplit_once('/').map(|(p, _)| p)
}

impl MiDWorkspace {
    /// Unified Retty-style translucent macOS sidebar:
    /// - Topbar row above holds traffic lights + sidebar toggle + frameless Notes/Todos/Search icons
    /// - Body: Files / Tags / Marks + single `+` (creates note & inline-renames) + Filter & Sort
    /// - Bottom: Vault note count + Settings button anchored on the bottom-right
    pub fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let filter_focused = self.input_focus == InputFocus::SidebarFilter;

        div()
            .flex()
            .flex_col()
            .w_full()
            .h_full()
            .pt(px(4.0))
            .pb(px(10.0))
            .px(px(10.0))
            .gap(px(6.0))
            // 1. Sub-tabs (Files | Tags | Marks) + single '+' button (instant create & inline rename!)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.0))
                            .child(self.sidebar_tab_btn(
                                "files",
                                self.tr("sidebar.files"),
                                Icon::Folder,
                                SidebarTab::Files,
                                cx,
                            ))
                            .child(self.sidebar_tab_btn(
                                "tags",
                                self.tr("sidebar.tags"),
                                Icon::Tag,
                                SidebarTab::Tags,
                                cx,
                            ))
                            .child(self.sidebar_tab_btn(
                                "marks",
                                self.tr("sidebar.marks"),
                                Icon::Bookmark,
                                SidebarTab::Bookmarks,
                                cx,
                            ))
                            .child(self.sidebar_tab_btn(
                                "todos",
                                self.tr("sidebar.todos"),
                                Icon::Todos,
                                SidebarTab::Todos,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("new-note-plus-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(26.0))
                            .h(px(24.0))
                            .rounded(px(6.0))
                            .bg(t.bg_glass_control)
                            .border_1()
                            .border_color(t.border_glass)
                            .hover(|s| s.bg(t.bg_hover))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                    this.show_add_menu(event.position, window, cx);
                                }),
                            )
                            .child(icon(Icon::Plus, px(13.5), t.text_primary)),
                    ),
            )
            // 3. Filter input + Sort button (replaces expand/collapse buttons!)
            .when(self.sidebar_tab == SidebarTab::Files && !self.vault_loading, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .id("sidebar-filter-input")
                                .relative()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .flex_1()
                                .min_w_0()
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(7.0))
                                .bg(t.bg_glass_control)
                                .border_1()
                                .border_color(if filter_focused {
                                    t.accent_primary
                                } else {
                                    t.border_glass
                                })
                                .cursor_text()
                                .text_xs()
                                .when(filter_focused, |d| {
                                    d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        if this.rename_target.is_some() {
                                            this.commit_rename(cx);
                                        }
                                        this.text_input_mouse_down(
                                            InputFocus::SidebarFilter,
                                            false,
                                            event,
                                            window,
                                        );
                                        cx.notify();
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.show_text_input_context_menu(
                                            InputFocus::SidebarFilter,
                                            event.position,
                                            window,
                                            cx,
                                        );
                                    }),
                                )
                                .child(icon(Icon::Search, px(12.0), t.text_muted))
                                .child(self.sidebar_filter.render_content(
                                    self.tr("sidebar.filter_placeholder"),
                                    filter_focused,
                                    t,
                                    px(13.0),
                                ))
                                .when(!self.sidebar_filter.is_empty(), |inner| {
                                    inner.child(
                                        div()
                                            .id("sidebar-filter-clear")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .w(px(16.0))
                                            .h(px(16.0))
                                            .rounded(px(4.0))
                                            .hover(|s| s.bg(t.bg_hover))
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.sidebar_filter.clear();
                                                this.rebuild_sidebar_rows();
                                                cx.notify();
                                            }))
                                            .child(icon(Icon::Close, px(11.0), t.text_muted)),
                                    )
                                }),
                        )
                        .child(
                            // Sort dropdown button (Latest Modified -> Latest Created -> Name)
                            div()
                                .id("sidebar-sort-btn")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(26.0))
                                .h(px(26.0))
                                .flex_shrink_0()
                                .rounded(px(7.0))
                                .bg(t.bg_glass_control)
                                .border_1()
                                .border_color(t.border_glass)
                                .hover(|s| s.bg(t.bg_hover))
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                        this.show_sort_menu(event.position, window, cx);
                                    }),
                                )
                                .child(icon(Icon::ArrowUpDown, px(13.0), t.text_secondary)),
                        ),
                )
            })
            // 4. Virtualized sidebar content (Files / Tags / Bookmarks)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .child(if self.vault_loading {
                        div()
                            .p(px(10.0))
                            .text_xs()
                            .text_color(t.accent_primary)
                            .child(self.tr("sidebar.scanning"))
                            .into_any_element()
                    } else {
                        match self.sidebar_tab {
                            SidebarTab::Files => self.render_files_tree(cx).into_any_element(),
                            SidebarTab::Tags => self.render_tags_list(cx).into_any_element(),
                            SidebarTab::Bookmarks => {
                                self.render_bookmarks_list(cx).into_any_element()
                            }
                            SidebarTab::Todos => {
                                self.render_todos_sidebar_list(cx).into_any_element()
                            }
                        }
                    }),
            )
            // 5. Bottom footer: Note count on left + Sync Now (when connected) & Settings toggle on bottom-right!
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .pt(px(4.0))
                    .border_t_1()
                    .border_color(t.border_glass)
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .child(format!(
                                "{} {} · {}",
                                self.vault.notes.len(),
                                self.tr("sidebar.notes_unit"),
                                self.sort_label(self.file_sort)
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .when(self.config.sync.mode != SyncMode::Off, |el| {
                                el.child(
                                    div()
                                        .id("sidebar-sync-now-btn")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .rounded(px(7.0))
                                        .cursor_pointer()
                                        .when(self.sync_in_progress, |d| {
                                            d.bg(t.accent_soft)
                                        })
                                        .when(
                                            !self.sync_in_progress && self.sync_last_error.is_some(),
                                            |d| d.bg(t.soft_bg(t.tag_emergency)),
                                        )
                                        .when(
                                            !self.sync_in_progress && self.sync_last_error.is_none(),
                                            |d| d.hover(|s| s.bg(t.bg_glass_hover)),
                                        )
                                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                            this.update_sync_popover_hover(Some(*hovered), None, cx);
                                            cx.notify();
                                        }))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.sync_popover_open = false;
                                            if this.sync_in_progress || this.sync_last_error.is_some()
                                            {
                                                this.sync_log_open = true;
                                            } else {
                                                this.trigger_sync(cx);
                                            }
                                            cx.notify();
                                        }))
                                        .child(if self.sync_in_progress {
                                            icon(Icon::Refresh, px(14.5), t.accent_primary)
                                                .with_animation(
                                                    "sidebar-sync-spin",
                                                    Animation::new(Duration::from_millis(900))
                                                        .repeat(),
                                                    |svg, delta| {
                                                        svg.with_transformation(
                                                            Transformation::rotate(percentage(
                                                                delta,
                                                            )),
                                                        )
                                                    },
                                                )
                                                .into_any_element()
                                        } else {
                                            icon(
                                                Icon::Refresh,
                                                px(14.5),
                                                if self.sync_last_error.is_some() {
                                                    t.tag_emergency
                                                } else {
                                                    t.text_secondary
                                                },
                                            )
                                            .into_any_element()
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .id("sidebar-settings-btn")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(px(7.0))
                                    .cursor_pointer()
                                    .when(self.settings_open, |el| {
                                        el.bg(t.bg_glass_selected)
                                            .border_1()
                                            .border_color(t.border_glass)
                                    })
                                    .when(!self.settings_open, |el| {
                                        el.hover(|s| s.bg(t.bg_glass_hover))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_settings();
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        Icon::Settings,
                                        px(15.0),
                                        if self.settings_open {
                                            t.accent_primary
                                        } else {
                                            t.text_secondary
                                        },
                                    )),
                            ),
                    ),
            )
    }

    fn sidebar_tab_btn(
        &self,
        id_key: &'static str,
        label: &'static str,
        ic: Icon,
        tab: SidebarTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let active = self.sidebar_tab == tab;
        div()
            .id(SharedString::from(format!("sbtab-{}", id_key)))
            .flex()
            .items_center()
            .gap(px(3.0))
            .px(px(5.5))
            .py(px(3.5))
            .rounded(px(6.0))
            .cursor_pointer()
            .whitespace_nowrap()
            .text_size(px(10.5))
            .when(active, |el| {
                el.bg(t.bg_glass_selected)
                    .text_color(t.accent_primary)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| {
                el.text_color(t.text_muted)
                    .hover(|s| s.bg(t.bg_glass_hover).text_color(t.text_primary))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.sidebar_tab = tab;
                cx.notify();
            }))
            .child(icon(
                ic,
                px(11.5),
                if active {
                    t.accent_primary
                } else {
                    t.text_muted
                },
            ))
            .child(label)
    }

    /// Virtualized O(visible_rows) file tree using GPUI's `uniform_list` with drag-and-drop
    /// support to move files into folders or back to the vault root directory.
    fn render_files_tree(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let row_count = self.sidebar_rows.len();
        let dragging = cx.has_active_drag();

        if row_count == 0 {
            let empty_msg = if !self.sidebar_filter.is_empty() {
                format!("No notes matching \"{}\"", self.sidebar_filter.text)
            } else {
                self.tr("sidebar.no_notes").to_string()
            };
            return div()
                .p(px(10.0))
                .text_xs()
                .text_color(t.text_muted)
                .child(empty_msg)
                .into_any_element();
        }

        let tree_list = uniform_list(
            "sidebar-files-list",
            row_count,
            cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                let t = this.theme;
                let active_rel = this.active_tab_ref().map(|tab| tab.rel_path.as_str());
                let rename_rel = this.rename_target.as_deref();
                let mut items = Vec::with_capacity(range.len());

                for idx in range {
                    let Some(row) = this.sidebar_rows.get(idx) else {
                        continue;
                    };
                    let el: AnyElement = match row {
                        SidebarRow::PinnedHeader { count, collapsed } => {
                            let chevron = if *collapsed {
                                Icon::ChevronRight
                            } else {
                                Icon::ChevronDown
                            };
                            let count = *count;
                            div()
                                .id(SharedString::from(format!("pinned-hdr-{}", idx)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .h(px(28.0))
                                .w_full()
                                .pl(px(4.0))
                                .pr(px(8.0))
                                .rounded(px(7.0))
                                .hover(|s| s.bg(t.bg_glass_hover))
                                .cursor_pointer()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.accent_primary)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pinned_section_collapsed =
                                        !this.pinned_section_collapsed;
                                    this.rebuild_sidebar_rows();
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .flex_1()
                                        .min_w_0()
                                        .child(icon(chevron, px(11.0), t.accent_primary))
                                        .child(icon(Icon::Pin, px(12.5), t.accent_primary))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .whitespace_nowrap()
                                                .child(this.tr("sidebar.pinned")),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .flex_shrink_0()
                                        .min_w(px(24.0))
                                        .pl(px(6.0))
                                        .text_right()
                                        .text_size(px(10.0))
                                        .text_color(t.text_muted)
                                        .child(format!("{}", count)),
                                )
                                .into_any_element()
                        }
                        SidebarRow::Folder {
                            name,
                            rel_path,
                            depth,
                            collapsed,
                            file_count,
                        } => {
                            let is_renaming =
                                this.rename_is_folder && rename_rel == Some(rel_path.as_str());
                            let rel = rel_path.clone();
                            let rel_ctx = rel_path.clone();
                            let rel_can_drop = rel_path.clone();
                            let rel_drag_over = rel_path.clone();
                            let rel_drop = rel_path.clone();
                            let chevron = if *collapsed {
                                Icon::ChevronRight
                            } else {
                                Icon::ChevronDown
                            };
                            let folder_ic = if *collapsed {
                                Icon::Folder
                            } else {
                                Icon::FolderOpen
                            };
                            let name = name.clone();
                            let count = *file_count;
                            let pad_left = px(4.0 + *depth as f32 * 13.0);

                            if is_renaming {
                                let ren_focused = this.input_focus == InputFocus::RenameNote;
                                div()
                                    .id(SharedString::from(format!("dir-ren-{}", idx)))
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .h(px(28.0))
                                    .w_full()
                                    .pl(pad_left)
                                    .pr(px(4.0))
                                    .rounded(px(7.0))
                                    .bg(t.bg_canvas)
                                    .border_1()
                                    .border_color(t.accent_primary)
                                    .text_xs()
                                    .cursor_text()
                                    .when(ren_focused, |d| {
                                        d.child(track_ime_bounds(this.ime_anchor_bounds.clone()))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.input_focus = InputFocus::RenameNote;
                                        cx.notify();
                                    }))
                                    .child(icon(folder_ic, px(13.5), t.accent_primary))
                                    .child(this.rename_input.render_content(
                                        "Folder name",
                                        ren_focused,
                                        t,
                                        px(13.0),
                                    ))
                                    .into_any_element()
                            } else {
                                div()
                                    .id(SharedString::from(format!("dir-{}", idx)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .h(px(28.0))
                                    .w_full()
                                    .pl(pad_left)
                                    .pr(px(8.0))
                                    .rounded(px(7.0))
                                    .hover(|s| s.bg(t.bg_glass_hover))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .can_drop(move |value, _, _| {
                                        value
                                            .downcast_ref::<DraggedSidebarFile>()
                                            .is_some_and(|d| {
                                                drag_would_change_folder(
                                                    d,
                                                    Some(rel_can_drop.as_str()),
                                                )
                                            })
                                    })
                                    .drag_over::<DraggedSidebarFile>(move |style, dragged, _, _| {
                                        if !drag_would_change_folder(
                                            dragged,
                                            Some(rel_drag_over.as_str()),
                                        ) {
                                            style
                                        } else {
                                            style
                                                .bg(t.accent_soft)
                                                .border_1()
                                                .border_color(t.accent_primary)
                                                .text_color(t.accent_primary)
                                        }
                                    })
                                    .on_drop(cx.listener(
                                        move |this, dragged: &DraggedSidebarFile, _, cx| {
                                            this.move_notes_to_folder(
                                                &dragged.rel_paths,
                                                Some(&rel_drop),
                                                cx,
                                            );
                                            cx.notify();
                                        },
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.rename_target.is_some() {
                                            this.commit_rename(cx);
                                        }
                                        this.toggle_folder_collapsed(&rel);
                                        cx.notify();
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                            this.show_sidebar_folder_context_menu(
                                                &rel_ctx,
                                                event.position,
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .flex_1()
                                            .min_w_0()
                                            .child(icon(chevron, px(11.0), t.text_muted))
                                            .child(icon(folder_ic, px(13.5), t.text_muted))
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
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .flex_shrink_0()
                                            .min_w(px(24.0))
                                            .pl(px(6.0))
                                            .text_right()
                                            .text_size(px(10.0))
                                            .text_color(t.text_muted)
                                            .child(format!("{}", count)),
                                    )
                                    .into_any_element()
                            }
                        }
                        SidebarRow::File {
                            rel_path,
                            file_name,
                            kind,
                            depth,
                            in_pinned_section,
                        } => {
                            let is_renaming = !*in_pinned_section
                                && !this.rename_is_folder
                                && rename_rel == Some(rel_path.as_str());
                            let is_active = active_rel == Some(rel_path.as_str());
                            let is_multi_selected = this.selected_files.contains(rel_path);
                            let is_bookmarked = this.vault.bookmarks.contains(rel_path);
                            let is_pinned = this.vault.pins.contains(rel_path);
                            let rel_open = rel_path.clone();
                            let rel_ctx = rel_path.clone();
                            let rel_star = rel_path.clone();
                            let rel_pin = rel_path.clone();
                            let fname = file_name.clone();
                            let drag_payload = if is_multi_selected && this.selected_files.len() > 1
                            {
                                let paths: Vec<String> =
                                    this.selected_files.iter().cloned().collect();
                                let lbl = format!("{} ({})", file_name, paths.len());
                                DraggedSidebarFile {
                                    rel_paths: paths,
                                    label: lbl,
                                    kind: *kind,
                                }
                            } else {
                                DraggedSidebarFile {
                                    rel_paths: vec![rel_path.clone()],
                                    label: file_name.clone(),
                                    kind: *kind,
                                }
                            };
                            let target_parent: Option<String> =
                                parent_folder_of(rel_path).map(|s| s.to_string());
                            let tp_can = target_parent.clone();
                            let tp_over = target_parent.clone();
                            let tp_drop = target_parent;
                            let pad_left = px(8.0 + *depth as f32 * 13.0);
                            let (file_ic, icon_color) = match kind {
                                NoteKind::Markdown => (
                                    Icon::FileText,
                                    if is_active || is_renaming {
                                        t.accent_primary
                                    } else {
                                        t.text_muted
                                    },
                                ),
                                NoteKind::PlainText => (Icon::FileCode, t.tag_easy),
                                NoteKind::Todo => (
                                    Icon::Todos,
                                    if is_active || is_renaming {
                                        t.accent_primary
                                    } else {
                                        t.success
                                    },
                                ),
                            };

                            if is_renaming {
                                // Inline renaming mode right inside the sidebar file row!
                                let ren_focused = this.input_focus == InputFocus::RenameNote;
                                div()
                                    .id(SharedString::from(format!("file-ren-{}", idx)))
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .h(px(28.0))
                                    .w_full()
                                    .pl(pad_left)
                                    .pr(px(4.0))
                                    .rounded(px(7.0))
                                    .bg(t.bg_canvas)
                                    .border_1()
                                    .border_color(t.accent_primary)
                                    .text_xs()
                                    .cursor_text()
                                    .when(ren_focused, |d| {
                                        d.child(track_ime_bounds(this.ime_anchor_bounds.clone()))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.input_focus = InputFocus::RenameNote;
                                        cx.notify();
                                    }))
                                    .child(icon(file_ic, px(13.5), icon_color))
                                    .child(this.rename_input.render_content(
                                        "filename.md",
                                        ren_focused,
                                        t,
                                        px(13.0),
                                    ))
                                    .into_any_element()
                            } else {
                                let row_group = SharedString::from(format!("file-row-{}", idx));
                                let pin_group = SharedString::from(format!("pin-btn-{}", idx));
                                let star_group = SharedString::from(format!("star-btn-{}", idx));
                                div()
                                    .id(SharedString::from(format!("file-{}", idx)))
                                    .group(row_group.clone())
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .h(px(28.0))
                                    .w_full()
                                    .pl(pad_left)
                                    .pr(px(4.0))
                                    .rounded(px(7.0))
                                    .cursor_pointer()
                                    .when(is_multi_selected, |el| {
                                        el.bg(t.accent_soft)
                                            .border_1()
                                            .border_color(t.accent_primary)
                                            .text_color(t.text_primary)
                                            .font_weight(FontWeight::MEDIUM)
                                    })
                                    .when(!is_multi_selected && is_active, |el| {
                                        el.bg(t.bg_glass_selected)
                                            .text_color(t.text_primary)
                                            .font_weight(FontWeight::MEDIUM)
                                    })
                                    .when(!is_multi_selected && !is_active, |el| {
                                        el.text_color(t.text_secondary)
                                            .hover(|s| s.bg(t.bg_glass_hover).text_color(t.text_primary))
                                    })
                                    .on_drag(drag_payload, move |dragged, _, _, cx| {
                                        let preview = DraggedFilePreview {
                                            label: dragged.label.clone(),
                                            kind: dragged.kind,
                                            theme: t,
                                        };
                                        cx.new(|_| preview)
                                    })
                                    .can_drop(move |value, _, _| {
                                        value
                                            .downcast_ref::<DraggedSidebarFile>()
                                            .is_some_and(|d| {
                                                drag_would_change_folder(d, tp_can.as_deref())
                                            })
                                    })
                                    .drag_over::<DraggedSidebarFile>(move |style, dragged, _, _| {
                                        if !drag_would_change_folder(dragged, tp_over.as_deref()) {
                                            style
                                        } else {
                                            style
                                                .bg(t.accent_soft)
                                                .border_1()
                                                .border_color(t.accent_primary)
                                        }
                                    })
                                    .on_drop(cx.listener(
                                        move |this, dragged: &DraggedSidebarFile, _, cx| {
                                            this.move_notes_to_folder(
                                                &dragged.rel_paths,
                                                tp_drop.as_deref(),
                                                cx,
                                            );
                                            cx.notify();
                                        },
                                    ))
                                    .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                        this.handle_sidebar_file_click(
                                            &rel_open,
                                            event.modifiers(),
                                            cx,
                                        );
                                        cx.notify();
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                            this.show_sidebar_file_context_menu(
                                                &rel_ctx,
                                                event.position,
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.5))
                                            .flex_1()
                                            .min_w_0()
                                            .text_xs()
                                            .child(icon(file_ic, px(13.5), icon_color))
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
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .flex_shrink_0()
                                            .pl(px(4.0))
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("pin-{}", idx)))
                                                    .group(pin_group.clone())
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .rounded(px(5.0))
                                                    .when(!is_pinned, |d| {
                                                        d.opacity(0.0).group_hover(
                                                            row_group.clone(),
                                                            |s| s.opacity(1.0),
                                                        )
                                                    })
                                                    .hover(|s| s.bg(t.bg_hover))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            cx.stop_propagation();
                                                            this.toggle_pin_note(&rel_pin, cx);
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child(
                                                        icon(
                                                            Icon::Pin,
                                                            px(11.5),
                                                            if is_pinned {
                                                                t.accent_primary
                                                            } else {
                                                                t.text_secondary
                                                            },
                                                        )
                                                        .group_hover(pin_group, |s| {
                                                            s.text_color(t.accent_primary)
                                                        }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!("star-{}", idx)))
                                                    .group(star_group.clone())
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .rounded(px(5.0))
                                                    .when(!is_bookmarked, |d| {
                                                        d.opacity(0.0).group_hover(row_group, |s| {
                                                            s.opacity(1.0)
                                                        })
                                                    })
                                                    .hover(|s| s.bg(t.bg_hover))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        let added =
                                                            this.vault.toggle_bookmark(&rel_star);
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
                                                    .child(
                                                        icon(
                                                            if is_bookmarked {
                                                                Icon::StarFilled
                                                            } else {
                                                                Icon::Star
                                                            },
                                                            px(12.0),
                                                            if is_bookmarked {
                                                                t.tag_important
                                                            } else {
                                                                t.text_secondary
                                                            },
                                                        )
                                                        .group_hover(star_group, |s| {
                                                            s.text_color(t.tag_important)
                                                        }),
                                                    ),
                                            ),
                                    )
                                    .into_any_element()
                            }
                        }
                    };
                    items.push(el);
                }

                items
            }),
        )
        .track_scroll(self.sidebar_scroll_handle.clone())
        .flex_1()
        .size_full();

        let selected_count = self.selected_files.len();

        div()
            .id("files-tree-root-drop")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .size_full()
            .rounded(px(8.0))
            .can_drop(|value, _, _| {
                value
                    .downcast_ref::<DraggedSidebarFile>()
                    .is_some_and(|d| drag_would_change_folder(d, None))
            })
            .drag_over::<DraggedSidebarFile>(move |style, dragged, _, _| {
                if drag_would_change_folder(dragged, None) {
                    style.border_1().border_color(t.accent_primary)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(|this, dragged: &DraggedSidebarFile, _, cx| {
                this.move_notes_to_folder(&dragged.rel_paths, None, cx);
                cx.notify();
            }))
            .when(selected_count > 1, |el| {
                el.child(
                    div()
                        .id("sidebar-multi-bar")
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .h(px(28.0))
                        .mb(px(4.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(t.accent_soft)
                        .border_1()
                        .border_color(t.accent_primary)
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.accent_primary)
                                .child(format!(
                                    "{} {}",
                                    selected_count,
                                    self.tr("sidebar.selected_count")
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("sidebar-multi-delete")
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .bg(t.tag_emergency)
                                        .text_color(rgb(0xffffff))
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            let files: Vec<String> =
                                                this.selected_files.iter().cloned().collect();
                                            this.confirm_delete_notes(files, window, cx);
                                            cx.notify();
                                        }))
                                        .child(self.tr("sidebar.delete_selected")),
                                )
                                .child(
                                    div()
                                        .id("sidebar-multi-clear")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded(px(5.0))
                                        .hover(|s| s.bg(t.bg_hover))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.selected_files.clear();
                                            this.selection_anchor = None;
                                            cx.notify();
                                        }))
                                        .child(icon(Icon::Close, px(11.0), t.text_secondary)),
                                ),
                        ),
                )
            })
            .when(dragging, |el| {
                el.child(
                    div()
                        .id("files-root-drop-banner")
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .h(px(26.0))
                        .mb(px(4.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .bg(t.bg_glass_control)
                        .border_1()
                        .border_color(t.border_strong)
                        .text_size(px(11.0))
                        .text_color(t.text_secondary)
                        .can_drop(|value, _, _| {
                            value
                                .downcast_ref::<DraggedSidebarFile>()
                                .is_some_and(|d| drag_would_change_folder(d, None))
                        })
                        .drag_over::<DraggedSidebarFile>(move |style, dragged, _, _| {
                            if drag_would_change_folder(dragged, None) {
                                style
                                    .bg(t.accent_soft)
                                    .border_color(t.accent_primary)
                                    .text_color(t.accent_primary)
                            } else {
                                style
                            }
                        })
                        .on_drop(cx.listener(|this, dragged: &DraggedSidebarFile, _, cx| {
                            this.move_notes_to_folder(&dragged.rel_paths, None, cx);
                            cx.notify();
                        }))
                        .child(icon(Icon::FolderOpen, px(12.0), t.accent_primary))
                        .child(self.tr("sidebar.drop_to_root")),
                )
            })
            .child(tree_list)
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
                format!("Indexing tags ({}/{})...", done, total)
            } else {
                self.tr("sidebar.no_tags").to_string()
            };
            return div()
                .p(px(10.0))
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
            .gap(px(2.0))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(tag) = this.selected_tag.clone() {
                        this.show_sidebar_tag_context_menu(&tag, ev.position, window, cx);
                    } else {
                        this.show_add_menu(ev.position, window, cx);
                    }
                    cx.notify();
                }),
            );

        if let Some((done, total)) = self.index_progress {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(t.accent_soft)
                    .text_xs()
                    .text_color(t.accent_primary)
                    .child(format!("Indexing tags ({}/{})...", done, total)),
            );
        }

        for (tag, files) in tags {
            let selected = self.selected_tag.as_deref() == Some(tag.as_str());
            let tag_click = tag.clone();
            let tag_ctx = tag.clone();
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
                            .rounded(px(7.0))
                            .cursor_pointer()
                            .text_xs()
                            .when(selected, |el| {
                                el.bg(t.soft_bg(tag_col))
                                    .text_color(tag_col)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!selected, |el| {
                                el.text_color(t.text_secondary)
                                    .hover(|s| s.bg(t.bg_glass_hover).text_color(t.text_primary))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.selected_tag.as_deref() == Some(tag_click.as_str()) {
                                    this.selected_tag = None;
                                } else {
                                    this.selected_tag = Some(tag_click.clone());
                                }
                                cx.notify();
                            }))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.show_sidebar_tag_context_menu(
                                        &tag_ctx,
                                        ev.position,
                                        window,
                                        cx,
                                    );
                                    cx.notify();
                                }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .min_w_0()
                                    .child(icon(Icon::Tag, px(12.0), tag_col))
                                    .child(
                                        div()
                                            .truncate()
                                            .whitespace_nowrap()
                                            .child(tag.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(5.0))
                                    .rounded(px(99.0))
                                    .bg(t.bg_glass_control)
                                    .text_size(px(10.0))
                                    .text_color(t.text_muted)
                                    .child(format!("{}", count)),
                            ),
                    )
                    .when(selected, |el| {
                        el.children(files.into_iter().take(80).map(|rel| {
                            let rel_open = rel.clone();
                            let rel_ctx = rel.clone();
                            div()
                                .id(SharedString::from(format!("tag-file-{}-{}", tag, rel)))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .pl(px(22.0))
                                .pr(px(8.0))
                                .py(px(4.0))
                                .rounded(px(5.0))
                                .hover(|s| s.bg(t.bg_glass_hover).text_color(t.text_primary))
                                .cursor_pointer()
                                .text_xs()
                                .text_color(t.text_muted)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_note(&rel_open, None);
                                    cx.notify();
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        this.show_sidebar_file_context_menu(
                                            &rel_ctx,
                                            ev.position,
                                            window,
                                            cx,
                                        );
                                        cx.notify();
                                    }),
                                )
                                .child(icon(Icon::FileText, px(11.5), t.text_muted))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .whitespace_nowrap()
                                        .child(rel),
                                )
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
                .p(px(10.0))
                .text_xs()
                .text_color(t.text_muted)
                .child(self.tr("sidebar.no_bookmarks"))
                .into_any_element();
        }

        div()
            .id("sidebar-bookmarks-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(2.0))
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
                    .py(px(5.5))
                    .rounded(px(7.0))
                    .hover(|s| s.bg(t.bg_glass_hover))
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
                            .child(icon(Icon::StarFilled, px(12.5), t.tag_important))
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
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(4.0))
                            .hover(|s| s.bg(t.bg_glass_hover))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.vault.toggle_bookmark(&rel_rm);
                                cx.notify();
                            }))
                            .child(icon(Icon::Close, px(11.0), t.text_muted)),
                    )
            }))
            .into_any_element()
    }

    fn render_todos_sidebar_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let mut todo_files: Vec<(String, String)> = self
            .vault
            .notes
            .iter()
            .filter(|n| n.kind == NoteKind::Todo)
            .map(|n| (n.rel_path.clone(), n.file_name.clone()))
            .collect();
        todo_files.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));

        let mut items = self.todos.items.clone();
        items.sort_by_key(|it| (it.done, it.start_time));

        if todo_files.is_empty() && items.is_empty() {
            return div()
                .p(px(10.0))
                .text_xs()
                .text_color(t.text_muted)
                .child(self.tr("sidebar.no_todos"))
                .into_any_element();
        }

        div()
            .id("sidebar-todos-scroll")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(px(4.0))
            .when(!todo_files.is_empty(), |el| {
                el.child(
                    div()
                        .px(px(6.0))
                        .pt(px(2.0))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child(format!("{} ({})", self.tr("sidebar.todo_files"), todo_files.len())),
                )
                .children(todo_files.into_iter().enumerate().map(|(fi, (rel, name))| {
                    let is_active = self.active_todo_rel.as_deref() == Some(rel.as_str());
                    let rel_open = rel.clone();
                    let rel_ctx = rel.clone();
                    div()
                        .id(SharedString::from(format!("sb-todo-file-{}", fi)))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(7.0))
                        .py(px(5.0))
                        .rounded(px(7.0))
                        .cursor_pointer()
                        .text_xs()
                        .when(is_active, |d| {
                            d.bg(t.bg_glass_selected)
                                .text_color(t.accent_primary)
                                .font_weight(FontWeight::MEDIUM)
                        })
                        .when(!is_active, |d| {
                            d.text_color(t.text_primary)
                                .hover(|s| s.bg(t.bg_glass_hover))
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_note(&rel_open, None);
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.show_sidebar_file_context_menu(
                                    &rel_ctx,
                                    event.position,
                                    window,
                                    cx,
                                );
                            }),
                        )
                        .child(icon(Icon::Todos, px(12.5), t.success))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .whitespace_nowrap()
                                .child(name),
                        )
                }))
            })
            .when(!items.is_empty(), |el| {
                let pending = items.iter().filter(|i| !i.done).count();
                el.child(
                    div()
                        .px(px(6.0))
                        .pt(px(6.0))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_muted)
                        .child(format!(
                            "{} ({}/{})",
                            self.tr("sidebar.todo_items"),
                            pending,
                            items.len()
                        )),
                )
                .children(items.into_iter().take(60).enumerate().map(|(ti, item)| {
                    let id_toggle = item.id.clone();
                    let id_ctx = item.id.clone();
                    let completed = item.done;
                    let title = item.title.clone();
                    let cat = item.category.clone();
                    div()
                        .id(SharedString::from(format!("sb-todo-item-{}", ti)))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(7.0))
                        .py(px(4.5))
                        .rounded(px(6.0))
                        .hover(|s| s.bg(t.bg_glass_hover))
                        .cursor_pointer()
                        .text_xs()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.search_open = false;
                            this.nav = crate::ui::ActiveNav::Todos;
                            cx.notify();
                        }))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.show_todo_context_menu(&id_ctx, event.position, window, cx);
                            }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("sb-todo-chk-{}", ti)))
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(16.0))
                                .h(px(16.0))
                                .flex_shrink_0()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.todos.toggle_done(&id_toggle);
                                    this.sync_active_todo_to_vault();
                                    cx.notify();
                                }))
                                .child(icon(
                                    if completed {
                                        Icon::CheckSquare
                                    } else {
                                        Icon::Square
                                    },
                                    px(12.5),
                                    if completed { t.success } else { t.text_muted },
                                )),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .whitespace_nowrap()
                                .when(completed, |d| d.line_through().text_color(t.text_muted))
                                .when(!completed, |d| d.text_color(t.text_primary))
                                .child(title),
                        )
                        .when(!cat.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(4.5))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_glass_control)
                                    .text_size(px(9.5))
                                    .text_color(t.text_muted)
                                    .child(cat),
                            )
                        })
                }))
            })
            .into_any_element()
    }
}
