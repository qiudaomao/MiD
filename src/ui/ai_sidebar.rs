use crate::ai::AiRole;
use crate::icons::{Icon, icon};
use crate::ui::{InputFocus, MiDWorkspace, track_ime_bounds};
use gpui::prelude::FluentBuilder;
use gpui::*;

impl MiDWorkspace {
    /// Right-side collapsible AI Assistant sidebar with `.mid/chats/*.jsonl` session persistence.
    pub fn render_ai_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let input_focused = self.input_focus == InputFocus::AiChat;
        let has_config = !self.config.ai.base_url.trim().is_empty();
        let model_label = if self.config.ai.model.trim().is_empty() {
            "gpt-4o-mini".to_string()
        } else {
            self.config.ai.model.clone()
        };
        let local_dev = self.config.effective_device_name();

        div()
            .flex()
            .flex_col()
            .w(px(336.0))
            .h_full()
            .bg(t.bg_canvas)
            .rounded(px(12.0))
            .border_1()
            .border_color(t.card_border)
            .shadow(t.card_shadow())
            // Header
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .h(px(38.0))
                    .px(px(12.0))
                    .rounded_t(px(11.0))
                    .bg(t.bg_elevated)
                    .border_b_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .child(icon(Icon::Sparkles, px(14.0), t.accent_primary))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_primary)
                                    .child(self.tr("ai.title")),
                            )
                            .child(
                                div()
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(t.bg_sidebar)
                                    .text_size(px(10.0))
                                    .text_color(t.text_muted)
                                    .truncate()
                                    .child(model_label),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .id("ai-new-chat-btn")
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .px(px(6.0))
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_new_ai_session();
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Plus, px(11.0), t.text_secondary))
                                    .child(self.tr("ai.new_chat")),
                            )
                            .child(
                                div()
                                    .id("ai-history-toggle")
                                    .px(px(6.0))
                                    .py(px(2.5))
                                    .rounded(px(5.0))
                                    .when(self.ai_history_open, |el| {
                                        el.bg(t.accent_soft).text_color(t.accent_primary)
                                    })
                                    .when(!self.ai_history_open, |el| {
                                        el.hover(|s| s.bg(t.bg_hover))
                                            .text_color(t.text_muted)
                                    })
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ai_history_open = !this.ai_history_open;
                                        if this.ai_history_open {
                                            this.refresh_ai_sessions();
                                        }
                                        cx.notify();
                                    }))
                                    .child(format!(
                                        "{} ({})",
                                        self.tr("ai.history"),
                                        self.ai_sessions.len()
                                    )),
                            )
                            .child(
                                div()
                                    .id("ai-settings-shortcut")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_open = true;
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Settings, px(12.5), t.text_muted)),
                            )
                            .child(
                                div()
                                    .id("ai-close-btn")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_ai_sidebar(cx);
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Close, px(12.5), t.text_muted)),
                            ),
                    ),
            )
            // Collapsible `.mid/chats/*.jsonl` session switcher
            .when(self.ai_history_open, |el| {
                el.child(
                    div()
                        .id("ai-history-list")
                        .flex()
                        .flex_col()
                        .max_h(px(180.0))
                        .overflow_y_scroll()
                        .p(px(8.0))
                        .gap(px(3.0))
                        .bg(t.bg_sidebar)
                        .border_b_1()
                        .border_color(t.border_subtle)
                        .when(self.ai_sessions.is_empty(), |inner| {
                            inner.child(
                                div()
                                    .px(px(6.0))
                                    .py(px(4.0))
                                    .text_xs()
                                    .text_color(t.text_muted)
                                    .child(self.tr("ai.no_sessions")),
                            )
                        })
                        .children(self.ai_sessions.iter().enumerate().map(|(si, sess)| {
                            let active = sess.id == self.ai_session_id;
                            let sid_open = sess.id.clone();
                            let sid_del = sess.id.clone();
                            div()
                                .id(SharedString::from(format!("ai-sess-{}", si)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .px(px(8.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .when(active, |d| {
                                    d.bg(t.accent_soft)
                                        .text_color(t.accent_primary)
                                        .font_weight(FontWeight::MEDIUM)
                                })
                                .when(!active, |d| {
                                    d.hover(|s| s.bg(t.bg_hover))
                                        .text_color(t.text_secondary)
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.select_ai_session(&sid_open);
                                    this.ai_history_open = false;
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .child(sess.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(t.text_muted)
                                                .child(format!("{}", sess.message_count)),
                                        )
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "ai-sess-del-{}",
                                                    si
                                                )))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .w(px(16.0))
                                                .h(px(16.0))
                                                .rounded(px(4.0))
                                                .hover(|s| s.bg(t.bg_hover))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    cx.stop_propagation();
                                                    this.remove_ai_session(&sid_del);
                                                    cx.notify();
                                                }))
                                                .child(icon(Icon::Close, px(9.5), t.text_muted)),
                                        ),
                                )
                        })),
                )
            })
            // Messages transcript
            .child(
                div()
                    .id("ai-messages-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(12.0))
                    .gap(px(10.0))
                    .when(self.ai_messages.is_empty(), |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .p(px(12.0))
                                .rounded(px(9.0))
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(t.border_subtle)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(t.text_secondary)
                                        .line_height(relative(1.5))
                                        .child(self.tr("ai.empty_hint")),
                                )
                                .when(!has_config, |d| {
                                    d.child(
                                        div()
                                            .id("ai-open-settings-btn")
                                            .px(px(9.0))
                                            .py(px(4.5))
                                            .rounded(px(6.0))
                                            .bg(t.accent_soft)
                                            .hover(|s| s.bg(t.bg_selected))
                                            .cursor_pointer()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.accent_primary)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings_open = true;
                                                cx.notify();
                                            }))
                                            .child(self.tr("settings.title")),
                                    )
                                }),
                        )
                    })
                    .children(self.ai_messages.iter().enumerate().map(|(mi, msg)| {
                        let is_user = msg.role == AiRole::User;
                        let show_dev =
                            !msg.device.is_empty() && msg.device != local_dev;
                        div()
                            .id(SharedString::from(format!("ai-msg-{}", mi)))
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .w_full()
                            .when(is_user, |el| el.items_end())
                            .when(show_dev, |el| {
                                el.child(
                                    div()
                                        .text_size(px(9.5))
                                        .text_color(t.text_muted)
                                        .child(msg.device.clone()),
                                )
                            })
                            .when(!is_user && !msg.tool_trace.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(px(4.0))
                                        .children(msg.tool_trace.iter().map(|tr| {
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(5.0))
                                                .bg(t.accent_soft)
                                                .font_family("monospace")
                                                .text_size(px(10.0))
                                                .text_color(t.accent_primary)
                                                .child(format!("⚡ {}", tr))
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .max_w_full()
                                    .px(px(10.0))
                                    .py(px(7.5))
                                    .rounded(px(9.0))
                                    .text_xs()
                                    .line_height(relative(1.5))
                                    .when(is_user, |d| {
                                        d.bg(t.accent_primary).text_color(rgb(0xffffff))
                                    })
                                    .when(!is_user, |d| {
                                        d.bg(t.bg_elevated)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .text_color(t.text_primary)
                                    })
                                    .child(msg.content.clone()),
                            )
                    }))
                    .when(self.ai_loading, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(8.0))
                                .bg(t.accent_soft)
                                .text_xs()
                                .text_color(t.accent_primary)
                                .child(icon(Icon::Sparkles, px(12.0), t.accent_primary))
                                .child(self.tr("ai.thinking")),
                        )
                    }),
            )
            // Bottom composer bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .flex_shrink_0()
                    .p(px(10.0))
                    .rounded_b(px(11.0))
                    .bg(t.bg_elevated)
                    .border_t_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .id("ai-chat-input")
                            .relative()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(8.0))
                            .bg(t.bg_input)
                            .border_1()
                            .border_color(if input_focused {
                                t.accent_primary
                            } else {
                                t.border_strong
                            })
                            .cursor_text()
                            .text_xs()
                            .when(input_focused, |d| {
                                d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus_handle.focus(window);
                                this.input_focus = InputFocus::AiChat;
                                cx.notify();
                            }))
                            .child(self.ai_input.render_content(
                                self.tr("ai.placeholder"),
                                input_focused,
                                t,
                                px(14.0),
                            )),
                    )
                    .child(
                        div()
                            .id("ai-send-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(28.0))
                            .h(px(28.0))
                            .flex_shrink_0()
                            .rounded(px(7.0))
                            .bg(if self.ai_loading {
                                t.bg_hover
                            } else {
                                t.accent_primary
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.send_ai_message(cx);
                                cx.notify();
                            }))
                            .child(icon(
                                Icon::Send,
                                px(13.0),
                                if self.ai_loading {
                                    t.text_muted
                                } else {
                                    rgb(0xffffff)
                                },
                            )),
                    ),
            )
    }
}
