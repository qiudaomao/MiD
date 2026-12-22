use crate::search::PaletteItemKind;
use crate::ui::MiDWorkspace;
use gpui::prelude::FluentBuilder;
use gpui::*;

impl MiDWorkspace {
    pub fn render_palette_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        // Uses pre-cached results — zero fuzzy scoring on render/hover/arrow keys!
        let items = &self.palette_results;
        let selected = self.palette_selected.min(items.len().saturating_sub(1));
        let trimmed = self.palette_query.trim();
        let active_prefix = trimmed.chars().next().filter(|c| matches!(c, '>' | '#' | '@'));

        let query_display = if self.palette_query.is_empty() {
            "Type file name, >action, #tag, or @todo...".to_string()
        } else {
            format!("{}▏", self.palette_query)
        };

        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(64.0))
            .bg(rgba(0x00000080))
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_palette();
                cx.notify();
            }))
            .child(
                div()
                    .id("palette-modal")
                    .flex()
                    .flex_col()
                    .w(px(620.0))
                    .max_h(px(490.0))
                    .rounded(px(12.0))
                    .bg(t.bg_elevated)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    .overflow_hidden()
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .child(
                        // Input bar
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(14.0))
                            .py(px(12.0))
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.accent_primary)
                                            .child("⌕"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_sm()
                                            .text_color(if self.palette_query.is_empty() {
                                                t.text_muted
                                            } else {
                                                t.text_primary
                                            })
                                            .child(query_display),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .when(!self.palette_query.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .id("pal-clear")
                                                .px(px(5.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .hover(|s| s.bg(t.bg_hover))
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(t.text_muted)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.palette_query.clear();
                                                    this.palette_selected = 0;
                                                    this.refresh_palette_results();
                                                    cx.notify();
                                                }))
                                                .child("Clear"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(t.bg_sidebar)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child("ESC"),
                                    ),
                            ),
                    )
                    .child(
                        // Quick scope filter pills
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(12.0))
                            .py(px(6.0))
                            .bg(t.bg_sidebar)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .children(
                                [
                                    ("All", None, ""),
                                    ("> Actions", Some('>'), ">"),
                                    ("# Tags", Some('#'), "#"),
                                    ("@ Todos", Some('@'), "@"),
                                ]
                                .into_iter()
                                .map(|(lbl, pfx, insert_pfx)| {
                                    let is_active = active_prefix == pfx;
                                    div()
                                        .id(SharedString::from(format!("pal-scope-{}", lbl)))
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .text_xs()
                                        .when(is_active, |el| {
                                            el.bg(t.accent_soft)
                                                .text_color(t.accent_primary)
                                                .font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(!is_active, |el| {
                                            el.text_color(t.text_muted)
                                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let stripped = this
                                                .palette_query
                                                .trim_start_matches(['>', '#', '@'])
                                                .trim_start()
                                                .to_string();
                                            this.palette_query = if insert_pfx.is_empty() {
                                                stripped
                                            } else {
                                                format!("{}{}", insert_pfx, stripped)
                                            };
                                            this.palette_selected = 0;
                                            this.refresh_palette_results();
                                            this.palette_scroll_handle.scroll_to_item(0);
                                            cx.notify();
                                        }))
                                        .child(lbl)
                                }),
                            ),
                    )
                    .child(
                        // Results list with ScrollHandle tracking
                        div()
                            .id("palette-results")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .overflow_y_scroll()
                            .track_scroll(&self.palette_scroll_handle)
                            .p(px(6.0))
                            .gap(px(2.0))
                            .when(items.is_empty(), |el| {
                                el.child(
                                    div()
                                        .p(px(20.0))
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child("No matching files, actions, tags, or todos."),
                                )
                            })
                            .children(items.iter().enumerate().map(|(i, item)| {
                                let is_sel = i == selected;
                                let item_click = item.clone();
                                let (icon, badge_col) = match &item.kind {
                                    PaletteItemKind::File(_) => ("▪", t.accent_primary),
                                    PaletteItemKind::Action(_) => ("⌘", t.tag_hard),
                                    PaletteItemKind::Tag(_) => ("#", t.tag_easy),
                                    PaletteItemKind::Todo(_) => ("☑", t.tag_important),
                                };

                                div()
                                    .id(SharedString::from(format!("pal-item-{}", i)))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(10.0))
                                    .py(px(7.0))
                                    .rounded(px(7.0))
                                    .cursor_pointer()
                                    .when(is_sel, |el| el.bg(t.bg_selected))
                                    .when(!is_sel, |el| el.hover(|s| s.bg(t.bg_hover)))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.execute_palette_item(&item_click, cx);
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(9.0))
                                            .flex_1()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .w(px(22.0))
                                                    .h(px(22.0))
                                                    .rounded(px(5.0))
                                                    .bg(t.soft_bg(badge_col))
                                                    .text_color(badge_col)
                                                    .text_xs()
                                                    .font_weight(FontWeight::BOLD)
                                                    .child(icon),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .gap(px(1.0))
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .whitespace_nowrap()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_primary)
                                                            .child(item.title.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .truncate()
                                                            .whitespace_nowrap()
                                                            .text_xs()
                                                            .text_color(t.text_muted)
                                                            .child(item.subtitle.clone()),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .pl(px(8.0))
                                            .when(!item.shortcut.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .px(px(6.0))
                                                        .py(px(1.5))
                                                        .rounded(px(4.0))
                                                        .bg(t.bg_sidebar)
                                                        .border_1()
                                                        .border_color(t.border_subtle)
                                                        .font_family("monospace")
                                                        .text_size(px(10.0))
                                                        .text_color(t.text_muted)
                                                        .child(item.shortcut.clone()),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded(px(4.0))
                                                    .bg(t.soft_bg(badge_col))
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(badge_col)
                                                    .child(item.badge.clone()),
                                            ),
                                    )
                            })),
                    )
                    .child(
                        // Footer hints
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(12.0))
                            .py(px(6.0))
                            .bg(t.bg_sidebar)
                            .border_t_1()
                            .border_color(t.border_subtle)
                            .text_size(px(10.5))
                            .text_color(t.text_muted)
                            .child(format!("{} result(s)", items.len()))
                            .child("↑↓ Navigate  ·  ↵ Open  ·  Esc Close"),
                    ),
            )
    }
}
