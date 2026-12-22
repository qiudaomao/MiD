use crate::ai::AiRole;
use crate::icons::{Icon, icon};
use crate::ui::{InputFocus, MiDWorkspace, track_ime_bounds};
use gpui::prelude::FluentBuilder;
use gpui::*;

impl MiDWorkspace {
    /// Right-side collapsible AI Assistant sidebar styled to match the translucent left sidebar:
    /// - Narrower 268px width directly over the window's native vibrancy backdrop
    /// - Floating chat bubbles for each user/assistant message
    /// - Live expanded tool-call progress while executing, auto-collapsed once finished (click to expand)
    /// - Auto-fetched model dropdown picker + `.mid/chats/*.jsonl` session history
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
            .w(px(268.0))
            .h_full()
            .pt(px(4.0))
            .pb(px(10.0))
            .px(px(10.0))
            .gap(px(7.0))
            // 1. Minimal translucent top bar (matches left sidebar controls)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .gap(px(4.0))
                    .child(
                        // Clickable Model picker pill
                        div()
                            .id("ai-model-pill")
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_1()
                            .min_w_0()
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(7.0))
                            .bg(t.bg_glass_control)
                            .border_1()
                            .border_color(if self.ai_model_picker_open {
                                t.accent_primary
                            } else {
                                t.border_glass
                            })
                            .hover(|s| s.bg(t.bg_glass_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ai_model_picker_open = !this.ai_model_picker_open;
                                this.ai_history_open = false;
                                if this.ai_model_picker_open && this.ai_models.is_empty() {
                                    this.fetch_ai_models(cx);
                                }
                                cx.notify();
                            }))
                            .child(icon(Icon::Sparkles, px(12.0), t.accent_primary))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .whitespace_nowrap()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .child(model_label),
                            )
                            .child(icon(Icon::ChevronDown, px(10.5), t.text_muted)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id("ai-new-chat-btn")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .bg(t.bg_glass_control)
                                    .border_1()
                                    .border_color(t.border_glass)
                                    .hover(|s| s.bg(t.bg_glass_hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.start_new_ai_session();
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Plus, px(12.5), t.text_primary)),
                            )
                            .child(
                                div()
                                    .id("ai-history-toggle")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .h(px(24.0))
                                    .px(px(6.0))
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .text_size(px(10.5))
                                    .when(self.ai_history_open, |el| {
                                        el.bg(t.bg_glass_selected)
                                            .text_color(t.accent_primary)
                                            .font_weight(FontWeight::SEMIBOLD)
                                    })
                                    .when(!self.ai_history_open, |el| {
                                        el.bg(t.bg_glass_control)
                                            .border_1()
                                            .border_color(t.border_glass)
                                            .hover(|s| s.bg(t.bg_glass_hover))
                                            .text_color(t.text_secondary)
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ai_history_open = !this.ai_history_open;
                                        this.ai_model_picker_open = false;
                                        if this.ai_history_open {
                                            this.refresh_ai_sessions();
                                        }
                                        cx.notify();
                                    }))
                                    .child(format!("{}", self.ai_sessions.len())),
                            )
                            .child(
                                div()
                                    .id("ai-close-btn")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .hover(|s| s.bg(t.bg_glass_hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_ai_sidebar(cx);
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Close, px(12.0), t.text_muted)),
                            ),
                    ),
            )
            // 2. Collapsible auto-fetched Model Picker dropdown
            .when(self.ai_model_picker_open, |el| {
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(px(9.0))
                        .bg(t.bg_canvas)
                        .border_1()
                        .border_color(t.border_glass)
                        .shadow_sm()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(9.0))
                                .py(px(5.0))
                                .bg(t.bg_elevated)
                                .border_b_1()
                                .border_color(t.border_subtle)
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_muted)
                                        .child(if self.ai_models_loading {
                                            self.tr("settings.fetching_models").to_string()
                                        } else {
                                            format!("Models ({})", self.ai_models.len())
                                        }),
                                )
                                .child(
                                    div()
                                        .id("ai-models-refresh-btn")
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .hover(|s| s.bg(t.bg_hover))
                                        .cursor_pointer()
                                        .text_size(px(10.5))
                                        .text_color(t.accent_primary)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.fetch_ai_models(cx);
                                            cx.notify();
                                        }))
                                        .child(icon(Icon::Refresh, px(10.5), t.accent_primary))
                                        .child(self.tr("settings.fetch_models")),
                                ),
                        )
                        .child(
                            div()
                                .id("ai-model-list-scroll")
                                .flex()
                                .flex_col()
                                .max_h(px(176.0))
                                .overflow_y_scroll()
                                .p(px(4.0))
                                .gap(px(2.0))
                                .when(self.ai_models.is_empty() && !self.ai_models_loading, |d| {
                                    d.child(
                                        div()
                                            .px(px(7.0))
                                            .py(px(5.0))
                                            .text_size(px(11.0))
                                            .text_color(t.text_muted)
                                            .child("Click Fetch Models or configure Base URL in Settings."),
                                    )
                                })
                                .children(self.ai_models.iter().enumerate().map(|(mi, m)| {
                                    let active = m == &self.config.ai.model;
                                    let chosen = m.clone();
                                    div()
                                        .id(SharedString::from(format!("ai-mdl-{}", mi)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .px(px(7.0))
                                        .py(px(4.5))
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .when(active, |d| {
                                            d.bg(t.accent_soft)
                                                .text_color(t.accent_primary)
                                                .font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(!active, |d| {
                                            d.text_color(t.text_secondary)
                                                .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select_ai_model(chosen.clone(), cx);
                                            this.ai_model_picker_open = false;
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(m.clone()),
                                        )
                                        .when(active, |d| d.child("✓"))
                                })),
                        ),
                )
            })
            // 3. Collapsible `.mid/chats/*.jsonl` session history panel
            .when(self.ai_history_open, |el| {
                el.child(
                    div()
                        .id("ai-history-list")
                        .flex()
                        .flex_col()
                        .max_h(px(172.0))
                        .overflow_y_scroll()
                        .p(px(6.0))
                        .gap(px(2.0))
                        .rounded(px(9.0))
                        .bg(t.bg_glass_control)
                        .border_1()
                        .border_color(t.border_glass)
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
                                .px(px(7.0))
                                .py(px(4.5))
                                .rounded(px(6.0))
                                .cursor_pointer()
                                .when(active, |d| {
                                    d.bg(t.bg_glass_selected)
                                        .text_color(t.accent_primary)
                                        .font_weight(FontWeight::MEDIUM)
                                })
                                .when(!active, |d| {
                                    d.hover(|s| s.bg(t.bg_glass_hover))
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
                                        .text_size(px(11.0))
                                        .child(sess.title.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(3.0))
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
                                                .w(px(15.0))
                                                .h(px(15.0))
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
            // 4. Floating bubble transcript directly over the translucent vibrancy backdrop
            .child(
                div()
                    .id("ai-messages-scroll")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py(px(2.0))
                    .gap(px(8.0))
                    .when(self.ai_messages.is_empty() && !self.ai_loading, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(7.0))
                                .p(px(11.0))
                                .rounded(px(11.0))
                                .bg(t.bg_glass_control)
                                .border_1()
                                .border_color(t.border_glass)
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(t.text_secondary)
                                        .line_height(relative(1.5))
                                        .child(self.tr("ai.empty_hint")),
                                )
                                .when(!has_config, |d| {
                                    d.child(
                                        div()
                                            .id("ai-open-settings-btn")
                                            .px(px(8.0))
                                            .py(px(4.0))
                                            .rounded(px(6.0))
                                            .bg(t.accent_soft)
                                            .hover(|s| s.bg(t.bg_selected))
                                            .cursor_pointer()
                                            .text_size(px(11.0))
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
                        let show_dev = !msg.device.is_empty() && msg.device != local_dev;
                        let has_tools = !is_user && !msg.tool_trace.is_empty();
                        // Tool calls are auto-collapsed once reply arrives; click to expand/collapse!
                        let tools_expanded = self.ai_expanded_tool_msgs.contains(&mi);
                        let tool_count = msg.tool_trace.len();

                        div()
                            .id(SharedString::from(format!("ai-msg-{}", mi)))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .w_full()
                            .when(is_user, |el| el.items_end().pl(px(18.0)))
                            .when(!is_user, |el| el.items_start().pr(px(10.0)))
                            .when(show_dev, |el| {
                                el.child(
                                    div()
                                        .px(px(4.0))
                                        .text_size(px(9.5))
                                        .text_color(t.text_muted)
                                        .child(msg.device.clone()),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .max_w_full()
                                    .px(px(10.5))
                                    .py(px(8.0))
                                    .rounded(px(12.0))
                                    .text_size(px(12.0))
                                    .line_height(relative(1.5))
                                    .when(is_user, |d| {
                                        d.rounded_br(px(4.0))
                                            .bg(t.accent_primary)
                                            .text_color(rgb(0xffffff))
                                    })
                                    .when(!is_user, |d| {
                                        d.rounded_bl(px(4.0))
                                            .bg(t.bg_canvas)
                                            .border_1()
                                            .border_color(t.border_glass)
                                            .shadow_xs()
                                            .text_color(t.text_primary)
                                    })
                                    // Auto-collapsed tool calls summary pill inside assistant bubble
                                    .when(has_tools, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(3.0))
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "ai-tools-toggle-{}",
                                                            mi
                                                        )))
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .px(px(6.0))
                                                        .py(px(2.5))
                                                        .rounded(px(6.0))
                                                        .bg(t.bg_elevated)
                                                        .hover(|s| s.bg(t.bg_hover))
                                                        .cursor_pointer()
                                                        .text_size(px(10.5))
                                                        .text_color(t.text_muted)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                if !this
                                                                    .ai_expanded_tool_msgs
                                                                    .remove(&mi)
                                                                {
                                                                    this.ai_expanded_tool_msgs
                                                                        .insert(mi);
                                                                }
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(icon(
                                                            if tools_expanded {
                                                                Icon::ChevronDown
                                                            } else {
                                                                Icon::ChevronRight
                                                            },
                                                            px(10.0),
                                                            t.text_muted,
                                                        ))
                                                        .child(format!(
                                                            "⚡ {} {}",
                                                            tool_count,
                                                            self.tr("ai.tools_used")
                                                        )),
                                                )
                                                .when(tools_expanded, |inner| {
                                                    inner.child(
                                                        div()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(2.0))
                                                            .pl(px(6.0))
                                                            .border_l_2()
                                                            .border_color(t.accent_soft)
                                                            .children(msg.tool_trace.iter().map(
                                                                |tr| {
                                                                    div()
                                                                        .font_family("monospace")
                                                                        .text_size(px(10.0))
                                                                        .text_color(t.text_muted)
                                                                        .child(format!("✓ {}", tr))
                                                                },
                                                            )),
                                                    )
                                                }),
                                        )
                                    })
                                    .child(msg.content.clone()),
                            )
                    }))
                    // Live EXPANDED tool-call progress bubble while AI is executing (auto-collapses when reply arrives!)
                    .when(self.ai_loading, |el| {
                        el.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(5.0))
                                .mr(px(10.0))
                                .px(px(10.5))
                                .py(px(8.0))
                                .rounded(px(12.0))
                                .rounded_bl(px(4.0))
                                .bg(t.bg_canvas)
                                .border_1()
                                .border_color(t.accent_primary)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.accent_primary)
                                        .child(icon(Icon::Sparkles, px(12.0), t.accent_primary))
                                        .child(self.tr("ai.thinking")),
                                )
                                .when(!self.ai_live_tools.is_empty(), |inner| {
                                    inner.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(3.0))
                                            .pl(px(6.0))
                                            .border_l_2()
                                            .border_color(t.accent_primary)
                                            .children(self.ai_live_tools.iter().map(|step| {
                                                let line = if step.done {
                                                    format!("✓ {} → {}", step.label, step.summary)
                                                } else {
                                                    format!(
                                                        "⟳ {} ({}…)",
                                                        step.label,
                                                        self.tr("ai.running_tool")
                                                    )
                                                };
                                                div()
                                                    .font_family("monospace")
                                                    .text_size(px(10.0))
                                                    .text_color(if step.done {
                                                        t.success
                                                    } else {
                                                        t.accent_primary
                                                    })
                                                    .child(line)
                                            })),
                                    )
                                }),
                        )
                    }),
            )
            // 5. Bottom translucent composer bar (matches left sidebar filter style)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .flex_shrink_0()
                    .pt(px(4.0))
                    .border_t_1()
                    .border_color(t.border_glass)
                    .child(
                        div()
                            .id("ai-chat-input")
                            .relative()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .px(px(8.0))
                            .py(px(5.5))
                            .rounded(px(8.0))
                            .bg(t.bg_glass_control)
                            .border_1()
                            .border_color(if input_focused {
                                t.accent_primary
                            } else {
                                t.border_glass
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
                            .w(px(26.0))
                            .h(px(26.0))
                            .flex_shrink_0()
                            .rounded(px(7.0))
                            .bg(if self.ai_loading {
                                t.bg_glass_control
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
                                px(12.5),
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
