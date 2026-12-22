use crate::icons::{Icon, icon};
use crate::search::PaletteItemKind;
use crate::ui::{MiDWorkspace, track_ime_bounds};
use gpui::prelude::FluentBuilder;
use gpui::*;

impl MiDWorkspace {
    pub fn render_palette_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let items = &self.palette_results;
        let selected = self.palette_selected.min(items.len().saturating_sub(1));
        let trimmed = self.palette_query.text.trim();
        let active_prefix = trimmed.chars().next().filter(|c| matches!(c, '>' | '#' | '@'));

        div()
            .id("palette-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(64.0))
            .bg(rgba(0x00000072))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }))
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
                        // Top input bar with matching rounded top corners (zero corner bleed!)
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(14.0))
                            .py(px(12.0))
                            .rounded_t(px(11.0))
                            .bg(t.bg_canvas)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .cursor_text()
                                    .child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                                    .child(icon(Icon::Search, px(15.0), t.accent_primary))
                                    .child(self.palette_query.render_content(
                                        self.tr("palette.placeholder"),
                                        true,
                                        t,
                                        px(16.0),
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_shrink_0()
                                    .gap(px(6.0))
                                    .when(!self.palette_query.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .id("pal-clear")
                                                .px(px(5.0))
                                                .py(px(1.5))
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
                                                .child(self.tr("palette.clear")),
                                        )
                                    })
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .bg(t.bg_elevated)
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
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .children(
                                [
                                    ("all", self.tr("palette.all"), None, ""),
                                    ("actions", self.tr("palette.actions"), Some('>'), ">"),
                                    ("tags", self.tr("palette.tags"), Some('#'), "#"),
                                    ("todos", self.tr("palette.todos"), Some('@'), "@"),
                                ]
                                .into_iter()
                                .map(|(id_key, lbl, pfx, insert_pfx)| {
                                    let is_active = active_prefix == pfx;
                                    div()
                                        .id(SharedString::from(format!("pal-scope-{}", id_key)))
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
                                                .text
                                                .trim_start_matches(['>', '#', '@'])
                                                .trim_start()
                                                .to_string();
                                            let next = if insert_pfx.is_empty() {
                                                stripped
                                            } else {
                                                format!("{}{}", insert_pfx, stripped)
                                            };
                                            this.palette_query.set_text(next);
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
                        // Results list with ScrollHandle tracking (occluded from background scroll!)
                        div()
                            .id("palette-results")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .track_scroll(&self.palette_scroll_handle)
                            .bg(t.bg_canvas)
                            .p(px(6.0))
                            .gap(px(2.0))
                            .when(items.is_empty(), |el| {
                                el.child(
                                    div()
                                        .p(px(20.0))
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child(self.tr("palette.empty")),
                                )
                            })
                            .children(items.iter().enumerate().map(|(i, item)| {
                                let is_sel = i == selected;
                                let item_click = item.clone();
                                let (ic, badge_col) = match &item.kind {
                                    PaletteItemKind::File(_) => (Icon::FileText, t.accent_primary),
                                    PaletteItemKind::Action(_) => (Icon::Sparkles, t.tag_hard),
                                    PaletteItemKind::Tag(_) => (Icon::Tag, t.tag_easy),
                                    PaletteItemKind::Todo(_) => (Icon::Todos, t.tag_important),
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
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.execute_palette_item(&item_click, window, cx);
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
                                                    .w(px(24.0))
                                                    .h(px(24.0))
                                                    .rounded(px(6.0))
                                                    .bg(t.soft_bg(badge_col))
                                                    .child(icon(ic, px(13.0), badge_col)),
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
                                            .flex_shrink_0()
                                            .gap(px(6.0))
                                            .pl(px(8.0))
                                            .when(!item.shortcut.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .px(px(6.0))
                                                        .py(px(1.5))
                                                        .rounded(px(4.0))
                                                        .bg(t.bg_elevated)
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
                        // Footer with matching bottom rounded corners (zero corner bleed!)
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded_b(px(11.0))
                            .bg(t.bg_elevated)
                            .border_t_1()
                            .border_color(t.border_subtle)
                            .text_size(px(10.5))
                            .text_color(t.text_muted)
                            .child(format!("{} {}", items.len(), self.tr("palette.results")))
                            .child(self.tr("palette.footer_hint")),
                    ),
            )
    }
}
