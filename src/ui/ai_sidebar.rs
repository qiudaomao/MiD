use crate::ai::AiRole;
use crate::icons::{Icon, icon};
use crate::parser::{
    MdBlock, MdInline, extract_nested_markdown_blocks_if_table, parse_markdown_blocks,
    serialize_markdown_table,
};
use crate::theme::Theme;
use crate::ui::editor_view::merge_selection_highlight;
use crate::ui::{
    InputFocus, MiDWorkspace, PreviewPos, PreviewSelection, clamp_char_boundary, track_ime_bounds,
    word_bounds_at,
};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::ops::Range;

impl MiDWorkspace {
    /// Right-side collapsible AI Assistant sidebar styled to match the translucent left sidebar:
    /// - Floating chat bubbles over the window's native vibrancy backdrop
    /// - Full Markdown rendering for assistant replies (headings, lists, inline styles, code blocks w/ copy, tables, blockquotes)
    /// - Mouse drag-to-select & Cmd/Ctrl+C copy + one-click Copy button + right-click menu on every message
    /// - Multi-line composer supporting Shift+Enter for newline & Enter to send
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

        // Clear stale TextLayout entries for this frame before repopulating during render
        self.ai_layouts.borrow_mut().clear();

        div()
            .flex()
            .flex_col()
            .w_full()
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
                let list_h = ((self.ai_models.len() as f32) * 26.0 + 10.0).clamp(38.0, 200.0);
                el.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_shrink_0()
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
                                .w_full()
                                .h(px(list_h))
                                .overflow_y_scroll()
                                .track_scroll(&self.ai_model_scroll_handle)
                                .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                                    cx.stop_propagation();
                                }))
                                .p(px(4.0))
                                .gap(px(2.0))
                                .when(
                                    self.ai_models.is_empty() && !self.ai_models_loading,
                                    |d| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(7.0))
                                                .py(px(5.0))
                                                .text_size(px(11.0))
                                                .text_color(t.text_muted)
                                                .child("Click Fetch Models or configure Base URL in Settings."),
                                        )
                                    },
                                )
                                .children(self.ai_models.iter().enumerate().map(|(mi, m)| {
                                    let active = m == &self.config.ai.model;
                                    let chosen = m.clone();
                                    div()
                                        .id(SharedString::from(format!("ai-mdl-{}", mi)))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .flex_shrink_0()
                                        .h(px(24.0))
                                        .px(px(7.0))
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .when(active, |d| {
                                            d.bg(t.accent_soft)
                                                .text_color(t.accent_primary)
                                                .font_weight(FontWeight::SEMIBOLD)
                                        })
                                        .when(!active, |d| {
                                            d.text_color(t.text_secondary).hover(|s| {
                                                s.bg(t.bg_hover).text_color(t.text_primary)
                                            })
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
                                                .whitespace_nowrap()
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
            // 4. Floating bubble transcript with selectable Markdown & one-click Copy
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
                        let tools_expanded = self.ai_expanded_tool_msgs.contains(&mi);
                        let tool_count = msg.tool_trace.len();
                        let raw_copy = msg.content.clone();

                        div()
                            .id(SharedString::from(format!("ai-msg-{}", mi)))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .w_full()
                            .when(is_user, |el| el.items_end().pl(px(18.0)))
                            .when(!is_user, |el| el.items_start().pr(px(6.0)))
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
                                    .w_full()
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
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.show_ai_message_context_menu(
                                                mi,
                                                event.position,
                                                window,
                                                cx,
                                            );
                                        }),
                                    )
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
                                    // Message content: full selectable Markdown for assistant, selectable plain text for user
                                    .child(if is_user {
                                        self.render_ai_selectable_text(
                                            mi,
                                            0,
                                            msg.content.clone(),
                                            Vec::new(),
                                            true,
                                            cx,
                                        )
                                        .into_any_element()
                                    } else {
                                        self.render_ai_markdown_body(mi, &msg.content, cx)
                                            .into_any_element()
                                    })
                                    // Compact Copy button bar at bottom-right of assistant replies
                                    .when(!is_user, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_end()
                                                .pt(px(2.0))
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "ai-msg-copy-{}",
                                                            mi
                                                        )))
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(3.5))
                                                        .px(px(6.0))
                                                        .py(px(2.0))
                                                        .rounded(px(5.0))
                                                        .hover(|s| s.bg(t.bg_hover))
                                                        .cursor_pointer()
                                                        .text_size(px(10.0))
                                                        .text_color(t.text_muted)
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                cx.stop_propagation();
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(
                                                                        raw_copy.clone(),
                                                                    ),
                                                                );
                                                                let msg = this.tr("ai.copied");
                                                                this.notify_toast(msg, cx);
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(icon(
                                                            Icon::Copy,
                                                            px(10.0),
                                                            t.text_muted,
                                                        ))
                                                        .child(self.tr("ai.copy")),
                                                ),
                                        )
                                    }),
                            )
                    }))
                    // Live EXPANDED tool-call progress bubble while AI is executing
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
            // 5. Bottom multi-line composer bar (Shift+Enter inserts newline, Enter sends)
            .child(
                div()
                    .flex()
                    .items_end()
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
                            .items_start()
                            .flex_1()
                            .min_w_0()
                            .min_h(px(28.0))
                            .max_h(px(120.0))
                            .overflow_y_scroll()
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
                            .line_height(relative(1.45))
                            .when(input_focused, |d| {
                                d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.text_input_mouse_down(
                                        InputFocus::AiChat,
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
                                        InputFocus::AiChat,
                                        event.position,
                                        window,
                                        cx,
                                    );
                                }),
                            )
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

    fn ai_selection_range_for_block(
        &self,
        msg_idx: usize,
        block_idx: usize,
        text_len: usize,
    ) -> Option<Range<usize>> {
        let (sel_msg, sel) = self.ai_selection?;
        if sel_msg != msg_idx || sel.is_empty() {
            return None;
        }
        let (start, end) = sel.ordered();
        if block_idx < start.block_idx || block_idx > end.block_idx {
            return None;
        }
        let s = if block_idx == start.block_idx {
            start.byte_offset.min(text_len)
        } else {
            0
        };
        let e = if block_idx == end.block_idx {
            end.byte_offset.min(text_len)
        } else {
            text_len
        };
        if s < e { Some(s..e) } else { None }
    }

    fn render_ai_selectable_text(
        &self,
        msg_idx: usize,
        block_idx: usize,
        text: String,
        base_highlights: Vec<(Range<usize>, HighlightStyle)>,
        is_user_bubble: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let sel_range = self.ai_selection_range_for_block(msg_idx, block_idx, text.len());
        let sel_bg = if is_user_bubble {
            hsla(0.0, 0.0, 1.0, 0.30).into()
        } else {
            t.selection_bg.into()
        };
        let final_highlights = if let Some(sel) = sel_range {
            merge_selection_highlight(base_highlights, sel, sel_bg)
        } else {
            base_highlights
        };

        let styled = if final_highlights.is_empty() {
            StyledText::new(text.clone())
        } else {
            StyledText::new(text.clone()).with_highlights(final_highlights)
        };
        let layout_handle = styled.layout().clone();
        self.ai_layouts
            .borrow_mut()
            .insert((msg_idx, block_idx), (text, layout_handle.clone()));

        div()
            .w_full()
            .min_w_0()
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.focus_handle.focus(window);
                    // Defocus text input so Ctrl/Cmd+C copies AI chat selection cleanly
                    if this.input_focus == InputFocus::AiChat {
                        this.input_focus = InputFocus::Editor;
                    }
                    let raw_text = this
                        .ai_layouts
                        .borrow()
                        .get(&(msg_idx, block_idx))
                        .map(|(s, _)| s.clone())
                        .unwrap_or_default();
                    let offset = match layout_handle.index_for_position(event.position) {
                        Ok(ix) | Err(ix) => clamp_char_boundary(&raw_text, ix),
                    };

                    if event.click_count >= 3 {
                        this.ai_selection = Some((
                            msg_idx,
                            PreviewSelection {
                                anchor: PreviewPos {
                                    block_idx,
                                    byte_offset: 0,
                                },
                                head: PreviewPos {
                                    block_idx,
                                    byte_offset: raw_text.len(),
                                },
                            },
                        ));
                        this.ai_dragging = false;
                    } else if event.click_count == 2 {
                        let range = word_bounds_at(&raw_text, offset);
                        this.ai_selection = Some((
                            msg_idx,
                            PreviewSelection {
                                anchor: PreviewPos {
                                    block_idx,
                                    byte_offset: range.start,
                                },
                                head: PreviewPos {
                                    block_idx,
                                    byte_offset: range.end,
                                },
                            },
                        ));
                        this.ai_dragging = false;
                    } else if event.modifiers.shift {
                        let anchor = this
                            .ai_selection
                            .filter(|(m, _)| *m == msg_idx)
                            .map(|(_, s)| s.anchor)
                            .unwrap_or(PreviewPos {
                                block_idx,
                                byte_offset: offset,
                            });
                        this.ai_selection = Some((
                            msg_idx,
                            PreviewSelection {
                                anchor,
                                head: PreviewPos {
                                    block_idx,
                                    byte_offset: offset,
                                },
                            },
                        ));
                        this.ai_dragging = true;
                    } else {
                        let pos = PreviewPos {
                            block_idx,
                            byte_offset: offset,
                        };
                        this.ai_selection = Some((
                            msg_idx,
                            PreviewSelection {
                                anchor: pos,
                                head: pos,
                            },
                        ));
                        this.ai_dragging = true;
                    }
                    cx.notify();
                }),
            )
            .child(styled)
    }

    fn render_ai_markdown_body(
        &self,
        msg_idx: usize,
        content: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let blocks = parse_markdown_blocks(content);
        if blocks.is_empty() {
            return div()
                .w_full()
                .min_w_0()
                .child(self.render_ai_selectable_text(
                    msg_idx,
                    0,
                    content.to_string(),
                    Vec::new(),
                    false,
                    cx,
                ));
        }

        let mut container = div().flex().flex_col().w_full().min_w_0().gap(px(5.0));
        let mut seq_idx = 0usize;
        container = self.append_ai_markdown_blocks(container, msg_idx, &mut seq_idx, blocks, true, cx);
        container
    }

    fn append_ai_markdown_blocks(
        &self,
        mut container: Div,
        msg_idx: usize,
        seq_idx: &mut usize,
        blocks: Vec<MdBlock>,
        allow_nested_fenced_table: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = self.theme;

        for block in blocks {
            match block {
                MdBlock::Heading { level, text } => {
                    let b_idx = *seq_idx;
                    *seq_idx += 1;
                    let sz = match level {
                        1 => px(14.5),
                        2 => px(13.5),
                        3 => px(12.5),
                        _ => px(12.0),
                    };
                    container = container.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pt(px(2.0))
                            .text_size(sz)
                            .font_weight(FontWeight::BOLD)
                            .text_color(t.text_primary)
                            .child(self.render_ai_selectable_text(
                                msg_idx,
                                b_idx,
                                text,
                                Vec::new(),
                                false,
                                cx,
                            )),
                    );
                }
                MdBlock::Paragraph(inlines) => {
                    let b_idx = *seq_idx;
                    *seq_idx += 1;
                    let (plain, hl) = build_ai_inlines(&inlines, t);
                    container = container.child(self.render_ai_selectable_text(
                        msg_idx,
                        b_idx,
                        plain,
                        hl,
                        false,
                        cx,
                    ));
                }
                MdBlock::ListItem {
                    ordered,
                    checked,
                    inlines,
                    ..
                } => {
                    let b_idx = *seq_idx;
                    *seq_idx += 1;
                    let (plain, hl) = build_ai_inlines(&inlines, t);
                    let bullet = if let Some(done) = checked {
                        if done { "☑".to_string() } else { "☐".to_string() }
                    } else if let Some(num) = ordered {
                        format!("{}.", num)
                    } else {
                        "•".to_string()
                    };
                    container = container.child(
                        div()
                            .flex()
                            .items_start()
                            .w_full()
                            .min_w_0()
                            .gap(px(5.0))
                            .pl(px(3.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(t.accent_primary)
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(bullet),
                            )
                            .child(self.render_ai_selectable_text(
                                msg_idx,
                                b_idx,
                                plain,
                                hl,
                                false,
                                cx,
                            )),
                    );
                }
                MdBlock::BlockQuote(quote_text) => {
                    let b_idx = *seq_idx;
                    *seq_idx += 1;
                    container = container.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .pl(px(8.0))
                            .py(px(3.0))
                            .border_l_2()
                            .border_color(t.accent_primary)
                            .bg(t.bg_elevated)
                            .rounded_r(px(5.0))
                            .text_color(t.text_secondary)
                            .child(self.render_ai_selectable_text(
                                msg_idx,
                                b_idx,
                                quote_text,
                                Vec::new(),
                                false,
                                cx,
                            )),
                    );
                }
                MdBlock::CodeBlock { language, code } => {
                    // Render Markdown/ASCII tables nested inside ``` / ```markdown blocks cleanly!
                    if allow_nested_fenced_table {
                        if let Some(nested_blocks) =
                            extract_nested_markdown_blocks_if_table(&language, &code)
                        {
                            let raw_copy = code.clone();
                            let card_id = *seq_idx;
                            let inner = self.append_ai_markdown_blocks(
                                div().flex().flex_col().w_full().min_w_0().gap(px(5.0)),
                                msg_idx,
                                seq_idx,
                                nested_blocks,
                                false,
                                cx,
                            );
                            container = container.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .min_w_0()
                                    .gap(px(4.0))
                                    .p(px(6.0))
                                    .rounded(px(7.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(inner)
                                    .child(
                                        div()
                                            .flex()
                                            .justify_end()
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "ai-fenced-tbl-copy-{}-{}",
                                                        msg_idx, card_id
                                                    )))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(3.0))
                                                    .px(px(5.0))
                                                    .py(px(1.0))
                                                    .rounded(px(4.0))
                                                    .hover(|s| s.bg(t.bg_hover))
                                                    .cursor_pointer()
                                                    .text_size(px(9.5))
                                                    .text_color(t.text_muted)
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(
                                                                raw_copy.clone(),
                                                            ),
                                                        );
                                                        let msg = this.tr("ai.copied");
                                                        this.notify_toast(msg, cx);
                                                        cx.notify();
                                                    }))
                                                    .child(icon(Icon::Copy, px(9.5), t.text_muted))
                                                    .child(self.tr("ai.copy")),
                                            ),
                                    ),
                            );
                            continue;
                        }
                    }

                    let b_idx = *seq_idx;
                    *seq_idx += 1;
                    let code_copy = code.clone();
                    let lang_lbl = if language.trim().is_empty() {
                        "code".to_string()
                    } else {
                        language
                    };
                    container = container.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .min_w_0()
                            .rounded(px(7.0))
                            .bg(t.bg_code)
                            .border_1()
                            .border_color(t.border_subtle)
                            .overflow_hidden()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .bg(t.bg_elevated)
                                    .border_b_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .font_family("monospace")
                                            .text_size(px(9.5))
                                            .text_color(t.text_muted)
                                            .child(lang_lbl),
                                    )
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "ai-code-copy-{}-{}",
                                                msg_idx, b_idx
                                            )))
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .hover(|s| s.bg(t.bg_hover))
                                            .cursor_pointer()
                                            .text_size(px(9.5))
                                            .text_color(t.text_muted)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    code_copy.clone(),
                                                ));
                                                let msg = this.tr("ai.copied");
                                                this.notify_toast(msg, cx);
                                                cx.notify();
                                            }))
                                            .child(icon(Icon::Copy, px(9.5), t.text_muted))
                                            .child(self.tr("ai.copy")),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .p(px(8.0))
                                    .font_family("monospace")
                                    .text_size(px(11.0))
                                    .line_height(relative(1.45))
                                    .text_color(t.text_primary)
                                    .child(self.render_ai_selectable_text(
                                        msg_idx,
                                        b_idx,
                                        code,
                                        Vec::new(),
                                        false,
                                        cx,
                                    )),
                            ),
                    );
                }
                MdBlock::MathBlock(tex) => {
                    let b_idx = *seq_idx;
                    *seq_idx += 1;
                    container = container.child(
                        div()
                            .w_full()
                            .min_w_0()
                            .p(px(7.0))
                            .rounded(px(6.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(t.border_subtle)
                            .font_family("monospace")
                            .text_size(px(11.0))
                            .text_color(t.accent_primary)
                            .child(self.render_ai_selectable_text(
                                msg_idx,
                                b_idx,
                                tex,
                                Vec::new(),
                                false,
                                cx,
                            )),
                    );
                }
                MdBlock::Table { headers, rows } => {
                    container = container.child(self.render_ai_visual_table(
                        msg_idx,
                        seq_idx,
                        &headers,
                        &rows,
                        cx,
                    ));
                }
                MdBlock::ThematicBreak => {
                    container = container.child(
                        div().w_full().h(px(1.0)).my(px(2.0)).bg(t.border_subtle),
                    );
                }
                MdBlock::Image { alt, path } => {
                    let b_idx = *seq_idx;
                    *seq_idx += 1;
                    let txt = if alt.is_empty() {
                        format!("[Image: {}]", path)
                    } else {
                        format!("[{}: {}]", alt, path)
                    };
                    container = container.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(t.text_muted)
                            .child(self.render_ai_selectable_text(
                                msg_idx,
                                b_idx,
                                txt,
                                Vec::new(),
                                false,
                                cx,
                            )),
                    );
                }
            }
        }

        container
    }

    /// Render a Markdown table as a genuine bordered visual grid inside AI Chat (with selectable cells & Copy).
    fn render_ai_visual_table(
        &self,
        msg_idx: usize,
        seq_idx: &mut usize,
        headers: &[String],
        rows: &[Vec<String>],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let col_count = headers
            .len()
            .max(rows.iter().map(|r| r.len()).max().unwrap_or(0))
            .max(1);
        let tbl_id = *seq_idx;
        let md_copy = serialize_markdown_table(headers, rows).join("\n");

        let mut header_cells: Vec<AnyElement> = Vec::with_capacity(col_count);
        for ci in 0..col_count {
            let b_idx = *seq_idx;
            *seq_idx += 1;
            let cell_text = headers.get(ci).cloned().unwrap_or_default();
            header_cells.push(
                div()
                    .flex_1()
                    .min_w(px(64.0))
                    .px(px(7.0))
                    .py(px(4.5))
                    .when(ci > 0, |d| d.border_l_1().border_color(t.border_subtle))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(10.5))
                    .text_color(t.text_primary)
                    .child(self.render_ai_selectable_text(
                        msg_idx,
                        b_idx,
                        cell_text,
                        Vec::new(),
                        false,
                        cx,
                    ))
                    .into_any_element(),
            );
        }

        let mut body_rows: Vec<AnyElement> = Vec::with_capacity(rows.len());
        for (ri, row) in rows.iter().enumerate() {
            let mut row_cells: Vec<AnyElement> = Vec::with_capacity(col_count);
            for ci in 0..col_count {
                let b_idx = *seq_idx;
                *seq_idx += 1;
                let cell_text = row.get(ci).cloned().unwrap_or_default();
                row_cells.push(
                    div()
                        .flex_1()
                        .min_w(px(64.0))
                        .px(px(7.0))
                        .py(px(4.0))
                        .when(ci > 0, |d| d.border_l_1().border_color(t.border_subtle))
                        .text_size(px(10.5))
                        .text_color(t.text_secondary)
                        .child(self.render_ai_selectable_text(
                            msg_idx,
                            b_idx,
                            cell_text,
                            Vec::new(),
                            false,
                            cx,
                        ))
                        .into_any_element(),
                );
            }
            body_rows.push(
                div()
                    .flex()
                    .w_full()
                    .border_t_1()
                    .border_color(t.border_subtle)
                    .when(ri % 2 == 1, |d| d.bg(t.bg_elevated))
                    .children(row_cells)
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .rounded(px(7.0))
            .bg(t.bg_canvas)
            .border_1()
            .border_color(t.border_subtle)
            .overflow_hidden()
            .child(
                div()
                    .id(SharedString::from(format!("ai-tbl-scroll-{}-{}", msg_idx, tbl_id)))
                    .w_full()
                    .overflow_x_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_full()
                            .when(!headers.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .w_full()
                                        .bg(t.bg_elevated)
                                        .children(header_cells),
                                )
                            })
                            .children(body_rows),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .px(px(6.0))
                    .py(px(2.0))
                    .bg(t.bg_elevated)
                    .border_t_1()
                    .border_color(t.border_subtle)
                    .child(
                        div()
                            .id(SharedString::from(format!("ai-tbl-copy-{}-{}", msg_idx, tbl_id)))
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .hover(|s| s.bg(t.bg_hover))
                            .cursor_pointer()
                            .text_size(px(9.5))
                            .text_color(t.text_muted)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                cx.write_to_clipboard(ClipboardItem::new_string(md_copy.clone()));
                                let msg = this.tr("ai.copied");
                                this.notify_toast(msg, cx);
                                cx.notify();
                            }))
                            .child(icon(Icon::Copy, px(9.5), t.text_muted))
                            .child(self.tr("ai.copy")),
                    ),
            )
    }
}

fn build_ai_inlines(inlines: &[MdInline], t: Theme) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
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
                full_text.push_str(tex);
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
            MdInline::WikiLink { target, alias } => {
                full_text.push_str(if alias.is_empty() { target } else { alias });
                highlights.push((
                    start..full_text.len(),
                    HighlightStyle {
                        color: Some(t.accent_primary.into()),
                        font_weight: Some(FontWeight::MEDIUM),
                        ..Default::default()
                    },
                ));
            }
            MdInline::Tag(tag) => {
                full_text.push('#');
                full_text.push_str(tag);
                highlights.push((
                    start..full_text.len(),
                    HighlightStyle {
                        color: Some(t.accent_primary.into()),
                        background_color: Some(t.accent_soft.into()),
                        ..Default::default()
                    },
                ));
            }
        }
    }

    (full_text, highlights)
}
