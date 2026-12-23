use crate::icons::{Icon, icon};
use crate::text_input::TextInputState;
use crate::todo::{PRESET_TAGS, TimelineZoom, TodoColor, compute_timeline_bar};
use crate::ui::{InputFocus, MiDWorkspace, TodoLayout, track_ime_bounds};
use chrono::{Duration, Local};
use gpui::prelude::FluentBuilder;
use gpui::*;

impl MiDWorkspace {
    pub fn render_todo_workspace(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let now = Local::now();
        let categories = self.todos.categories();
        // Zero-clone index list instead of cloning every TodoItem on each render!
        let item_indices = self.todos.filtered_sorted_indices(
            self.todo_category_filter.as_deref(),
            self.todo_tag_filter.as_deref(),
            self.todo_show_done,
            self.todo_sort,
        );

        let (active_count, done_count) = self.todos.completion_stats();
        let total_count = active_count + done_count;
        let completion_frac = if total_count == 0 {
            0.0
        } else {
            done_count as f32 / total_count as f32
        };
        let active_todo_name = self
            .active_todo_rel
            .as_deref()
            .and_then(|p| p.rsplit('/').next())
            .unwrap_or(crate::todo::DEFAULT_TODO_FILENAME)
            .to_string();
        let todo_files = self.vault.todo_files();

        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .w_full()
            .rounded_t(px(11.0))
            .bg(t.bg_canvas)
            .child(
                // Compact Header bar: active `xxx.todo.md` + completion progress + file switcher + layout & sort
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .gap(px(8.0))
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded_t(px(11.0))
                    .bg(t.bg_elevated)
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(icon(Icon::Todos, px(14.5), t.success))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.text_primary)
                                    .truncate()
                                    .child(active_todo_name),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(99.0))
                                    .bg(t.bg_canvas)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .text_size(px(10.5))
                                    .text_color(t.text_muted)
                                    .child(format!(
                                        "{} {} · {} {}",
                                        active_count,
                                        self.tr("todo.active"),
                                        done_count,
                                        self.tr("todo.done")
                                    )),
                            )
                            .when(total_count > 0, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .w(px(64.0))
                                                .h(px(5.0))
                                                .rounded(px(99.0))
                                                .bg(t.bg_input)
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(relative(completion_frac))
                                                        .rounded(px(99.0))
                                                        .bg(t.success),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(t.success)
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(format!(
                                                    "{}%",
                                                    (completion_frac * 100.0).round() as usize
                                                )),
                                        ),
                                )
                            })
                            .when(todo_files.len() > 1, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .pl(px(4.0))
                                        .children(todo_files.iter().take(5).enumerate().map(
                                            |(i, rel)| {
                                                let is_cur = self.active_todo_rel.as_deref()
                                                    == Some(rel.as_str());
                                                let rel_click = rel.clone();
                                                let short = rel
                                                    .rsplit('/')
                                                    .next()
                                                    .unwrap_or(rel)
                                                    .strip_suffix(".todo.md")
                                                    .unwrap_or(rel)
                                                    .to_string();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "todo-file-pill-{}",
                                                        i
                                                    )))
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded(px(5.0))
                                                    .cursor_pointer()
                                                    .text_size(px(10.5))
                                                    .when(is_cur, |d| {
                                                        d.bg(t.accent_soft)
                                                            .text_color(t.accent_primary)
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                    })
                                                    .when(!is_cur, |d| {
                                                        d.bg(t.bg_sidebar)
                                                            .text_color(t.text_muted)
                                                            .hover(|s| {
                                                                s.bg(t.bg_hover)
                                                                    .text_color(t.text_primary)
                                                            })
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.open_note(&rel_click, None);
                                                        cx.notify();
                                                    }))
                                                    .child(short)
                                            },
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("todo-new-file-btn")
                                    .px(px(7.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(t.bg_canvas)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .hover(|s| s.bg(t.bg_hover).border_color(t.border_strong))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.create_and_rename_todo_file(cx);
                                        cx.notify();
                                    }))
                                    .child(self.tr("todo.new_file")),
                            )
                            .child(
                                div()
                                    .id("todo-sort-btn")
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(t.bg_canvas)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .hover(|s| s.bg(t.bg_hover).border_color(t.border_strong))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(t.text_primary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.todo_sort = this.todo_sort.next();
                                        cx.notify();
                                    }))
                                    .child(format!(
                                        "{}: {}",
                                        self.tr("todo.sort"),
                                        self.todo_sort.label()
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .p(px(2.0))
                                    .rounded(px(6.0))
                                    .bg(t.bg_input)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(self.todo_layout_pill(
                                        "list",
                                        self.tr("todo.list"),
                                        TodoLayout::ListOnly,
                                        cx,
                                    ))
                                    .child(self.todo_layout_pill(
                                        "split",
                                        self.tr("todo.split"),
                                        TodoLayout::Split,
                                        cx,
                                    ))
                                    .child(self.todo_layout_pill(
                                        "timeline",
                                        self.tr("todo.timeline"),
                                        TodoLayout::TimelineOnly,
                                        cx,
                                    )),
                            ),
                    ),
            )
            .child(self.render_todo_quick_add(cx))
            .child(self.render_todo_filter_bar(&categories, cx))
            .child(
                div()
                    .id("todo-main-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(12.0))
                    .gap(px(12.0))
                    .when(
                        self.todo_layout == TodoLayout::ListOnly
                            || self.todo_layout == TodoLayout::Split,
                        |el| el.child(self.render_todo_list_section(&item_indices, now, cx)),
                    )
                    .when(
                        self.todo_layout == TodoLayout::TimelineOnly
                            || self.todo_layout == TodoLayout::Split,
                        |el| el.child(self.render_timeline_section(&item_indices, now, cx)),
                    ),
            )
    }

    fn todo_layout_pill(
        &self,
        id_key: &'static str,
        label: &'static str,
        layout: TodoLayout,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let active = self.todo_layout == layout;
        div()
            .id(SharedString::from(format!("td-lay-{}", id_key)))
            .px(px(8.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .text_xs()
            .when(active, |el| {
                el.bg(t.accent_soft)
                    .text_color(t.accent_primary)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| {
                el.text_color(t.text_muted)
                    .hover(|s| s.text_color(t.text_primary))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.todo_layout = layout;
                cx.notify();
            }))
            .child(label)
    }

    fn render_todo_quick_add(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let d = &self.todo_draft;

        div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .px(px(14.0))
            .py(px(8.0))
            .bg(t.bg_elevated)
            .border_b_1()
            .border_color(t.border_subtle)
            .child(
                // Row 1: Title + Category + Start Time + Add button
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(self.todo_input_box(
                        "todo-title-in",
                        &d.title,
                        self.tr("todo.add_placeholder"),
                        self.input_focus == InputFocus::TodoTitle,
                        InputFocus::TodoTitle,
                        true,
                        px(240.0),
                        cx,
                    ))
                    .child(self.todo_input_box(
                        "todo-cat-in",
                        &d.category,
                        self.tr("todo.category_placeholder"),
                        self.input_focus == InputFocus::TodoCategory,
                        InputFocus::TodoCategory,
                        false,
                        px(110.0),
                        cx,
                    ))
                    .child(self.todo_input_box(
                        "todo-start-in",
                        &d.start_input,
                        self.tr("todo.start_placeholder"),
                        self.input_focus == InputFocus::TodoStartTime,
                        InputFocus::TodoStartTime,
                        false,
                        px(120.0),
                        cx,
                    ))
                    .child(
                        div()
                            .id("todo-add-submit")
                            .px(px(14.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(t.accent_primary)
                            .text_color(rgb(0xffffff))
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_todo_from_draft(cx);
                                cx.notify();
                            }))
                            .child(self.tr("todo.add_btn")),
                    ),
            )
            .child(
                // Row 2: Color swatches + Tag toggles + Custom tag + Start presets
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(div().text_xs().text_color(t.text_muted).child(self.tr("todo.color")))
                                    .children(TodoColor::ALL.iter().copied().map(|color| {
                                        let selected = d.color == color;
                                        div()
                                            .id(SharedString::from(format!("col-{}", color.name())))
                                            .w(px(15.0))
                                            .h(px(15.0))
                                            .rounded(px(99.0))
                                            .bg(color.rgb())
                                            .cursor_pointer()
                                            .when(selected, |el| {
                                                el.border_2().border_color(t.text_primary)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.todo_draft.color = color;
                                                cx.notify();
                                            }))
                                    })),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(div().text_xs().text_color(t.text_muted).child(self.tr("todo.tags")))
                                    .children(PRESET_TAGS.iter().copied().map(|tag| {
                                        let on = d
                                            .tags
                                            .iter()
                                            .any(|x| x.eq_ignore_ascii_case(tag));
                                        let c = t.tag_color(tag);
                                        div()
                                            .id(SharedString::from(format!("draft-tag-{}", tag)))
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(px(99.0))
                                            .cursor_pointer()
                                            .text_xs()
                                            .when(on, |el| {
                                                el.bg(t.soft_bg(c))
                                                    .text_color(c)
                                                    .border_1()
                                                    .border_color(c)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                            })
                                            .when(!on, |el| {
                                                el.bg(t.bg_sidebar)
                                                    .text_color(t.text_muted)
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(pos) = this
                                                    .todo_draft
                                                    .tags
                                                    .iter()
                                                    .position(|x| x.eq_ignore_ascii_case(tag))
                                                {
                                                    this.todo_draft.tags.remove(pos);
                                                } else {
                                                    this.todo_draft.tags.push(tag.to_string());
                                                }
                                                cx.notify();
                                            }))
                                            .child(tag)
                                    }))
                                    .child(self.todo_input_box(
                                        "todo-custom-tag-in",
                                        &d.custom_tag,
                                        "+tag",
                                        self.input_focus == InputFocus::TodoCustomTag,
                                        InputFocus::TodoCustomTag,
                                        false,
                                        px(76.0),
                                        cx,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(div().text_xs().text_color(t.text_muted).child(self.tr("todo.start")))
                            .children(
                                [
                                    ("-3d", "-3d"),
                                    ("-1d", "-1d"),
                                    ("Now", "now"),
                                    ("+1d", "+1d"),
                                    ("+3d", "+3d"),
                                ]
                                .into_iter()
                                .map(|(lbl, val)| {
                                    let active = d.start_input.text.eq_ignore_ascii_case(val);
                                    div()
                                        .id(SharedString::from(format!("st-pre-{}", val)))
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .text_xs()
                                        .when(active, |el| {
                                            el.bg(t.accent_soft)
                                                .text_color(t.accent_primary)
                                                .font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(!active, |el| {
                                            el.bg(t.bg_sidebar)
                                                .text_color(t.text_muted)
                                                .hover(|s| s.text_color(t.text_primary))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.todo_draft.start_input.set_text(val);
                                            cx.notify();
                                        }))
                                        .child(lbl)
                                }),
                            ),
                    ),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn todo_input_box(
        &self,
        id: &'static str,
        state: &TextInputState,
        placeholder: &str,
        focused: bool,
        focus_target: InputFocus,
        grow: bool,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;

        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .when(grow, |el| el.flex_1().min_w(width))
            .when(!grow, |el| el.w(width))
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(6.0))
            .bg(t.bg_input)
            .border_1()
            .border_color(if focused {
                t.accent_primary
            } else {
                t.border_subtle
            })
            .cursor_text()
            .text_xs()
            .when(focused, |d| {
                d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.text_input_mouse_down(focus_target, false, event, window);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_text_input_context_menu(focus_target, event.position, window, cx);
                }),
            )
            .child(state.render_content(placeholder, focused, t, px(13.0)))
    }

    fn render_todo_filter_bar(
        &self,
        categories: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let has_filters = self.todo_category_filter.is_some() || self.todo_tag_filter.is_some();

        let mut cat_chips: Vec<AnyElement> = Vec::with_capacity(categories.len() + 1);
        cat_chips.push(self.cat_filter_chip(self.tr("todo.all"), None, cx).into_any_element());
        for cat in categories {
            cat_chips.push(
                self.cat_filter_chip(cat, Some(cat.clone()), cx)
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .px(px(14.0))
            .py(px(5.0))
            .bg(t.bg_sidebar)
            .border_b_1()
            .border_color(t.border_subtle)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().text_xs().text_color(t.text_muted).child(self.tr("todo.category")))
                    .children(cat_chips),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().text_xs().text_color(t.text_muted).child(self.tr("todo.tag")))
                    .children(PRESET_TAGS.iter().copied().map(|tag| {
                        let active = self
                            .todo_tag_filter
                            .as_deref()
                            .is_some_and(|x| x.eq_ignore_ascii_case(tag));
                        let c = t.tag_color(tag);
                        div()
                            .id(SharedString::from(format!("flt-tag-{}", tag)))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(99.0))
                            .cursor_pointer()
                            .text_xs()
                            .when(active, |el| {
                                el.bg(t.soft_bg(c))
                                    .text_color(c)
                                    .border_1()
                                    .border_color(c)
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!active, |el| {
                                el.bg(t.bg_elevated)
                                    .text_color(t.text_muted)
                                    .hover(|s| s.text_color(t.text_primary))
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this
                                    .todo_tag_filter
                                    .as_deref()
                                    .is_some_and(|x| x.eq_ignore_ascii_case(tag))
                                {
                                    this.todo_tag_filter = None;
                                } else {
                                    this.todo_tag_filter = Some(tag.to_string());
                                }
                                cx.notify();
                            }))
                            .child(format!("● {}", tag))
                    }))
                    .when(has_filters, |el| {
                        el.child(
                            div()
                                .id("flt-clear-all")
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(5.0))
                                .bg(t.soft_bg(t.tag_emergency))
                                .text_color(t.tag_emergency)
                                .cursor_pointer()
                                .text_xs()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.todo_category_filter = None;
                                    this.todo_tag_filter = None;
                                    cx.notify();
                                }))
                                .child(self.tr("todo.clear")),
                        )
                    })
                    .child(
                        div()
                            .id("flt-show-done")
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(t.border_subtle)
                            .hover(|s| s.bg(t.bg_hover))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(t.text_muted)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.todo_show_done = !this.todo_show_done;
                                cx.notify();
                            }))
                            .child(if self.todo_show_done {
                                self.tr("todo.hide_done")
                            } else {
                                self.tr("todo.show_done")
                            }),
                    ),
            )
    }

    fn cat_filter_chip(
        &self,
        label: &str,
        value: Option<String>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let active = self.todo_category_filter == value;
        let lbl = label.to_string();
        div()
            .id(SharedString::from(format!("flt-cat-{}", lbl)))
            .px(px(8.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .cursor_pointer()
            .text_xs()
            .when(active, |el| {
                el.bg(t.accent_soft)
                    .text_color(t.accent_primary)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| {
                el.bg(t.bg_elevated)
                    .text_color(t.text_muted)
                    .hover(|s| s.text_color(t.text_primary))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.todo_category_filter = value.clone();
                cx.notify();
            }))
            .child(lbl)
    }

    fn render_todo_list_section(
        &self,
        indices: &[usize],
        now: chrono::DateTime<Local>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;

        div()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .child(
                div()
                    .pb(px(2.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_muted)
                    .child(format!("{} ({})", self.tr("todo.list_header"), indices.len())),
            )
            .when(indices.is_empty(), |el| {
                el.child(
                    div()
                        .p(px(12.0))
                        .rounded(px(7.0))
                        .bg(t.bg_elevated)
                        .border_1()
                        .border_color(t.border_subtle)
                        .text_xs()
                        .text_color(t.text_muted)
                        .child(self.tr("todo.empty")),
                )
            })
            .children(indices.iter().map(|&idx| {
                let item = &self.todos.items[idx];
                let id_done = item.id.clone();
                let id_col = item.id.clone();
                let id_minus = item.id.clone();
                let id_plus = item.id.clone();
                let id_del = item.id.clone();
                let id_ctx = item.id.clone();
                let id_dbl = item.id.clone();
                let rel_label = item.relative_start_label(now);
                let start_fmt = item.start_time.format("%b %d %H:%M").to_string();

                // Sleek single-line compact todo row (right-click to edit / change category / toggle tags!)
                div()
                    .id(SharedString::from(format!("td-row-{}", item.id)))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_subtle)
                    .hover(|s| s.border_color(t.border_strong))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.show_todo_context_menu(&id_ctx, event.position, window, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            if event.click_count >= 2 {
                                cx.stop_propagation();
                                this.start_editing_todo(&id_dbl, InputFocus::TodoEditTitle, window);
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .id(SharedString::from(format!("td-chk-{}", item.id)))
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
                                        this.todos.toggle_done(&id_done);
                                        this.sync_active_todo_to_vault();
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        if item.done {
                                            Icon::CheckSquare
                                        } else {
                                            Icon::Square
                                        },
                                        px(13.5),
                                        if item.done { t.success } else { t.text_muted },
                                    )),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("td-bar-{}", item.id)))
                                    .w(px(4.0))
                                    .h(px(16.0))
                                    .flex_shrink_0()
                                    .rounded(px(2.0))
                                    .bg(item.color.rgb())
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.todos.cycle_color(&id_col);
                                        this.sync_active_todo_to_vault();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .whitespace_nowrap()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if item.done {
                                        t.text_muted
                                    } else {
                                        t.text_primary
                                    })
                                    .when(item.done, |el| el.line_through())
                                    .child(item.title.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_shrink_0()
                                    .gap(px(4.0))
                                    .when(!item.category.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .px(px(5.0))
                                                .py(px(0.5))
                                                .rounded(px(4.0))
                                                .bg(t.bg_sidebar)
                                                .text_size(px(10.0))
                                                .text_color(t.text_secondary)
                                                .child(item.category.clone()),
                                        )
                                    })
                                    .children(item.tags.iter().map(|tag| {
                                        let c = t.tag_color(tag);
                                        div()
                                            .px(px(5.0))
                                            .py(px(0.5))
                                            .rounded(px(99.0))
                                            .bg(t.soft_bg(c))
                                            .text_color(c)
                                            .text_size(px(10.0))
                                            .child(tag.clone())
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(t.text_muted)
                                    .child(start_fmt),
                            )
                            .child(
                                div()
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.soft_bg(item.color.rgb()))
                                    .text_color(item.color.rgb())
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(rel_label),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("td-m1d-{}", item.id)))
                                    .px(px(4.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_sidebar)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .cursor_pointer()
                                    .text_size(px(10.0))
                                    .text_color(t.text_muted)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.todos.shift_start_days(&id_minus, -1);
                                        this.sync_active_todo_to_vault();
                                        cx.notify();
                                    }))
                                    .child("-1d"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("td-p1d-{}", item.id)))
                                    .px(px(4.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_sidebar)
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .cursor_pointer()
                                    .text_size(px(10.0))
                                    .text_color(t.text_muted)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.todos.shift_start_days(&id_plus, 1);
                                        this.sync_active_todo_to_vault();
                                        cx.notify();
                                    }))
                                    .child("+1d"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("td-del-{}", item.id)))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(18.0))
                                    .h(px(18.0))
                                    .rounded(px(4.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.todos.delete(&id_del);
                                        this.sync_active_todo_to_vault();
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Close, px(11.0), t.text_muted)),
                            ),
                    )
            }))
    }

    fn render_timeline_section(
        &self,
        indices: &[usize],
        now: chrono::DateTime<Local>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let (past_days, future_days) = self.todo_zoom.span_days();
        let total_days = (past_days + future_days) as usize;
        let start_day = now - Duration::days(past_days);

        let tick_count = total_days.clamp(3, 7);
        let mut ticks = Vec::with_capacity(tick_count + 1);
        for i in 0..=tick_count {
            let offset_hours = ((past_days + future_days) * 24 * i as i64) / tick_count as i64;
            let dt = start_day + Duration::hours(offset_hours);
            ticks.push(dt.format("%b %d").to_string());
        }

        let now_frac = past_days as f32 / (past_days + future_days) as f32;

        div()
            .flex()
            .flex_col()
            .gap(px(5.0))
            .p(px(11.0))
            .rounded(px(9.0))
            .bg(t.bg_elevated)
            .border_1()
            .border_color(t.border_subtle)
            .child(
                // Timeline Header + Zoom controls
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_muted)
                                    .child(self.tr("todo.timeline_header")),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.accent_soft)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.accent_primary)
                                    .child(format!("▼ NOW ({})", now.format("%b %d %H:%M"))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(4.0))
                            .children(
                                [TimelineZoom::Day, TimelineZoom::Week, TimelineZoom::Month]
                                    .into_iter()
                                    .map(|z| {
                                        let active = self.todo_zoom == z;
                                        div()
                                            .id(SharedString::from(format!("tz-{}", z.label())))
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .text_xs()
                                            .when(active, |el| {
                                                el.bg(t.accent_soft)
                                                    .text_color(t.accent_primary)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                            })
                                            .when(!active, |el| {
                                                el.bg(t.bg_sidebar)
                                                    .text_color(t.text_muted)
                                                    .hover(|s| s.text_color(t.text_primary))
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.todo_zoom = z;
                                                cx.notify();
                                            }))
                                            .child(z.label())
                                    }),
                            ),
                    ),
            )
            .child(
                // Axis date labels row (wide 360px title column so longer titles stay readable!)
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .pb(px(3.0))
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .w(px(360.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .child(self.tr("todo.task_hint")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .justify_between()
                            .children(ticks.into_iter().map(|lbl| {
                                div().text_size(px(10.5)).text_color(t.text_muted).child(lbl)
                            })),
                    )
                    .child(
                        div()
                            .w(px(54.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .child(self.tr("todo.span")),
                    ),
            )
            .children(indices.iter().map(|&idx| {
                let item = &self.todos.items[idx];
                let (bar, _) = compute_timeline_bar(item, now, self.todo_zoom);
                let width_frac = (bar.end_frac - bar.start_frac).max(0.025);
                let color = item.color.rgb();
                let rel_label = item.relative_start_label(now);
                let id_toggle = item.id.clone();
                let id_ctx = item.id.clone();

                div()
                    .id(SharedString::from(format!("tl-row-{}", item.id)))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(4.0))
                    .py(px(2.5))
                    .rounded(px(5.0))
                    .hover(|s| s.bg(t.bg_hover))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.todos.toggle_done(&id_toggle);
                        this.sync_active_todo_to_vault();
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
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .w(px(360.0))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(px(4.0))
                                    .h(px(13.0))
                                    .flex_shrink_0()
                                    .rounded(px(2.0))
                                    .bg(color),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .whitespace_nowrap()
                                    .text_xs()
                                    .when(item.done, |d| d.line_through())
                                    .text_color(if item.done {
                                        t.text_muted
                                    } else {
                                        t.text_primary
                                    })
                                    .child(item.title.clone()),
                            ),
                    )
                    .child(
                        // Horizontal timeline track with vertical grid ticks, NOW line, and task bar
                        div()
                            .relative()
                            .flex_1()
                            .h(px(18.0))
                            .rounded(px(4.0))
                            .bg(t.bg_sidebar)
                            .children((1..tick_count).map(|ti| {
                                let frac = ti as f32 / tick_count as f32;
                                div()
                                    .absolute()
                                    .top(px(0.0))
                                    .bottom(px(0.0))
                                    .left(relative(frac))
                                    .w(px(1.0))
                                    .bg(t.border_subtle)
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .top(px(0.0))
                                    .bottom(px(0.0))
                                    .left(relative(now_frac))
                                    .w(px(2.0))
                                    .bg(t.accent_primary),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(3.0))
                                    .h(px(12.0))
                                    .left(relative(bar.start_frac))
                                    .w(relative(width_frac))
                                    .rounded(px(3.5))
                                    .when(item.done, |el| {
                                        el.bg(t.soft_bg(t.success))
                                            .border_1()
                                            .border_color(t.success)
                                    })
                                    .when(!item.done && bar.is_future, |el| {
                                        el.bg(t.soft_bg(color))
                                            .border_1()
                                            .border_color(color)
                                    })
                                    .when(!item.done && !bar.is_future, |el| el.bg(color)),
                            ),
                    )
                    .child(
                        div()
                            .w(px(54.0))
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(if item.done { t.success } else { color })
                            .font_weight(FontWeight::MEDIUM)
                            .child(if item.done {
                                self.tr("todo.done_badge").to_string()
                            } else {
                                rel_label
                            }),
                    )
            }))
    }

    /// Floating modal for editing a Todo's content/title, category, color, and tags.
    pub fn render_todo_edit_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let categories = self.todos.categories();
        let custom_existing_tags: Vec<String> = self
            .todo_edit_tags
            .iter()
            .filter(|tag| !PRESET_TAGS.iter().any(|p| p.eq_ignore_ascii_case(tag)))
            .cloned()
            .collect();

        div()
            .id("todo-edit-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(hsla(0.0, 0.0, 0.0, 0.35))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.cancel_edit_todo();
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("todo-edit-card")
                    .occlude()
                    .flex()
                    .flex_col()
                    .w(px(460.0))
                    .max_w(px(520.0))
                    .p(px(16.0))
                    .gap(px(11.0))
                    .rounded(px(12.0))
                    .bg(t.bg_canvas)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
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
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.text_primary)
                                    .child(self.tr("todo.edit_title")),
                            )
                            .child(
                                div()
                                    .id("todo-edit-close")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_edit_todo();
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Close, px(13.0), t.text_muted)),
                            ),
                    )
                    // Title / Content input
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(self.tr("todo.add_placeholder")),
                            )
                            .child(self.todo_input_box(
                                "todo-edit-title-in",
                                &self.todo_edit_title,
                                self.tr("todo.add_placeholder"),
                                self.input_focus == InputFocus::TodoEditTitle,
                                InputFocus::TodoEditTitle,
                                true,
                                px(200.0),
                                cx,
                            )),
                    )
                    // Category input + quick existing category chips
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(self.tr("todo.category")),
                            )
                            .child(self.todo_input_box(
                                "todo-edit-cat-in",
                                &self.todo_edit_category,
                                self.tr("todo.category_placeholder"),
                                self.input_focus == InputFocus::TodoEditCategory,
                                InputFocus::TodoEditCategory,
                                true,
                                px(200.0),
                                cx,
                            ))
                            .when(!categories.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(4.0))
                                        .children(categories.into_iter().enumerate().map(
                                            |(ci, cat)| {
                                                let active = self
                                                    .todo_edit_category
                                                    .text
                                                    .trim()
                                                    .eq_ignore_ascii_case(&cat);
                                                let chosen = cat.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "todo-edit-cat-chip-{}",
                                                        ci
                                                    )))
                                                    .px(px(7.0))
                                                    .py(px(2.0))
                                                    .rounded(px(5.0))
                                                    .cursor_pointer()
                                                    .text_size(px(10.5))
                                                    .when(active, |d| {
                                                        d.bg(t.accent_soft)
                                                            .text_color(t.accent_primary)
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                    })
                                                    .when(!active, |d| {
                                                        d.bg(t.bg_sidebar)
                                                            .border_1()
                                                            .border_color(t.border_subtle)
                                                            .text_color(t.text_secondary)
                                                            .hover(|s| s.bg(t.bg_hover))
                                                    })
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.todo_edit_category
                                                            .set_text(chosen.clone());
                                                        cx.notify();
                                                    }))
                                                    .child(cat)
                                            },
                                        )),
                                )
                            }),
                    )
                    // Color swatches
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(self.tr("todo.color")),
                            )
                            .children(TodoColor::ALL.iter().copied().map(|color| {
                                let selected = self.todo_edit_color == color;
                                div()
                                    .id(SharedString::from(format!("edit-col-{}", color.name())))
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded(px(99.0))
                                    .bg(color.rgb())
                                    .cursor_pointer()
                                    .when(selected, |el| {
                                        el.border_2().border_color(t.text_primary)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.todo_edit_color = color;
                                        cx.notify();
                                    }))
                            })),
                    )
                    // Tags: preset toggles + existing custom tags + add custom tags input
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(self.tr("todo.tags")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(5.0))
                                    .children(PRESET_TAGS.iter().copied().map(|tag| {
                                        let on = self
                                            .todo_edit_tags
                                            .iter()
                                            .any(|x| x.eq_ignore_ascii_case(tag));
                                        let c = t.tag_color(tag);
                                        div()
                                            .id(SharedString::from(format!("edit-tag-{}", tag)))
                                            .px(px(8.0))
                                            .py(px(2.5))
                                            .rounded(px(99.0))
                                            .cursor_pointer()
                                            .text_xs()
                                            .when(on, |el| {
                                                el.bg(t.soft_bg(c))
                                                    .text_color(c)
                                                    .border_1()
                                                    .border_color(c)
                                                    .font_weight(FontWeight::SEMIBOLD)
                                            })
                                            .when(!on, |el| {
                                                el.bg(t.bg_sidebar)
                                                    .text_color(t.text_muted)
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(pos) = this
                                                    .todo_edit_tags
                                                    .iter()
                                                    .position(|x| x.eq_ignore_ascii_case(tag))
                                                {
                                                    this.todo_edit_tags.remove(pos);
                                                } else {
                                                    this.todo_edit_tags.push(tag.to_string());
                                                }
                                                cx.notify();
                                            }))
                                            .child(tag)
                                    }))
                                    .children(custom_existing_tags.into_iter().enumerate().map(
                                        |(ci, tag)| {
                                            let rm = tag.clone();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "edit-ctag-{}",
                                                    ci
                                                )))
                                                .flex()
                                                .items_center()
                                                .gap(px(4.0))
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(99.0))
                                                .bg(t.accent_soft)
                                                .text_color(t.accent_primary)
                                                .text_xs()
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.todo_edit_tags.retain(|x| {
                                                        !x.eq_ignore_ascii_case(&rm)
                                                    });
                                                    cx.notify();
                                                }))
                                                .child(format!("#{} ×", tag))
                                        },
                                    )),
                            )
                            .child(self.todo_input_box(
                                "todo-edit-ctag-in",
                                &self.todo_edit_custom_tag,
                                "+tag1, tag2",
                                self.input_focus == InputFocus::TodoEditCustomTag,
                                InputFocus::TodoEditCustomTag,
                                true,
                                px(200.0),
                                cx,
                            )),
                    )
                    // Footer buttons
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .pt(px(4.0))
                            .child(
                                div()
                                    .id("todo-edit-cancel-btn")
                                    .px(px(12.0))
                                    .py(px(5.5))
                                    .rounded(px(6.0))
                                    .bg(t.bg_sidebar)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(t.text_secondary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.cancel_edit_todo();
                                        cx.notify();
                                    }))
                                    .child(self.tr("todo.cancel")),
                            )
                            .child(
                                div()
                                    .id("todo-edit-save-btn")
                                    .px(px(14.0))
                                    .py(px(5.5))
                                    .rounded(px(6.0))
                                    .bg(t.accent_primary)
                                    .text_color(rgb(0xffffff))
                                    .cursor_pointer()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.commit_edit_todo(cx);
                                        cx.notify();
                                    }))
                                    .child(self.tr("todo.save_changes")),
                            ),
                    ),
            )
    }
}
