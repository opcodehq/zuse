//! Transcript activity uses compact disclosures with task-specific details.
use super::*;
use crate::localization::message as tr;
use crate::{
    assets::icon,
    shell::{column, control, label, row},
};
use zuse_i18n::messages as msg;

impl WorkspaceView {
    pub(super) fn activity_part(
        &self,
        message_id: &str,
        part: &Value,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let reasoning = part["kind"] == "reasoning";
        let key = format!(
            "{message_id}:{}:{}",
            part["kind"].as_str().unwrap_or_default(),
            part["id"].as_str().unwrap_or_default()
        );
        let expanded = self.expanded_parts.contains(&key);
        let call = &part["call"];
        let kind = call["kind"].as_str().unwrap_or_default();
        let (name, glyph) = match kind {
            "exec" => ("Run command", "terminal"),
            "readFile" => ("Read file", "file-code"),
            "writeFile" => ("Write file", "file-code"),
            "editFile" | "applyPatch" => ("Edit file", "file-code"),
            "search" => ("Search files", "file-tree"),
            "glob" => ("Find files", "folder"),
            "webFetch" | "webSearch" => ("Search the web", "globe"),
            "todo" => ("Update plan", "check"),
            "mcp" => (call["tool"].as_str().unwrap_or("Connected tool"), "globe"),
            _ => (call["name"].as_str().unwrap_or("Tool call"), "terminal"),
        };
        // Zuse's plugin tools name the plugin and what it did, with its logo.
        let plugin_call = (kind == "mcp")
            .then(|| {
                zuse_protocol::plugin_tools::plugin_tool_call(
                    call["server"].as_str().unwrap_or_default(),
                    call["tool"].as_str().unwrap_or_default(),
                    call.get("input"),
                )
            })
            .flatten();
        let plugin_logo = plugin_call.as_ref().and_then(|call| {
            let domain = zuse_protocol::plugin_tools::bundled_domain(call.plugin_id.as_deref()?)?;
            let path = format!("plugin-icons/{domain}");
            zuse_icons::load_plugin_icon(&path).map(|_| SharedString::from(path))
        });
        let plugin_label = plugin_call.as_ref().map(|call| call.label());
        let legacy_computer_label = if part["computerLabel"].is_null() {
            part["output"]
                .as_str()
                .or_else(|| self.complete_tool_output(part["outputRef"].as_str()?))
                .and_then(|output| {
                    let call = serde_json::from_value(call.clone()).ok()?;
                    zuse_model::parts::computer_result_label(&call, output)
                })
        } else {
            None
        };
        let computer_label = part["computerLabel"]
            .as_str()
            .or(legacy_computer_label.as_deref());
        let name = if reasoning {
            "Thought process"
        } else {
            computer_label.or(plugin_label.as_deref()).unwrap_or(name)
        };
        let glyph = if computer_label.is_some() {
            "monitor"
        } else {
            glyph
        };
        let detail = ["command", "path", "pattern", "query", "url"]
            .into_iter()
            .find_map(|field| call[field].as_str());
        let failed = part["isError"] == true;
        let resolved = part["resolved"] == true;
        let color = if failed {
            0xe49a91
        } else if resolved || reasoning {
            0x858585
        } else {
            0xd7ad85
        };
        let toggle = key.clone();
        let mut view = column().gap_2().child(
            row()
                .id(SharedString::from(format!("expand-{key}")))
                .role(Role::Button)
                .aria_label(SharedString::from(format!(
                    "{} {name}",
                    if expanded { "Collapse" } else { "Expand" }
                )))
                .cursor_pointer()
                .rounded_md()
                .py_1()
                .gap_2()
                .text_color(rgb(0xa3a3a3))
                .hover(|d| d.bg(rgb(0x181818)))
                .child(
                    icon(if expanded {
                        "alt-arrow-down"
                    } else {
                        "alt-arrow-right"
                    })
                    .size(px(11.))
                    .text_color(rgb(0x777777)),
                )
                .child(match plugin_logo.filter(|_| !reasoning) {
                    Some(logo) => img(logo).size(px(14.)).rounded(px(3.)).into_any_element(),
                    None => icon(if reasoning { "clock-circle" } else { glyph })
                        .size(px(14.))
                        .text_color(rgb(color))
                        .into_any_element(),
                })
                .child(div().text_size(px(12.)).child(name.to_owned()))
                .when_some(detail.map(str::to_owned), |d, text| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family("Geist Mono")
                            .text_size(px(11.))
                            .text_color(rgb(0x858585))
                            .text_ellipsis()
                            .child(text),
                    )
                })
                .when(!reasoning && (!resolved || failed), |d| {
                    d.child(
                        label(if failed {
                            crate::localization::text("chat-attempts_failed", cx)
                        } else if resolved {
                            crate::localization::text("chat-voice_stop", cx)
                        } else {
                            crate::localization::text("chat-attempts_running", cx)
                        })
                        .text_size(px(10.))
                        .text_color(rgb(color)),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.expanded_parts.remove(&toggle) {
                        this.expanded_parts.insert(toggle.clone());
                    }
                    cx.notify();
                })),
        );
        if expanded {
            let mut body = column()
                .ml_3()
                .pl_4()
                .border_l_1()
                .border_color(rgb(0x303030))
                .gap_3();
            if reasoning {
                body = body.child(
                    div()
                        .text_size(px(13.))
                        .line_height(px(22.))
                        .text_color(rgb(0xa3a3a3))
                        .child(part["text"].as_str().unwrap_or_default().to_owned()),
                );
            } else {
                let input = if kind == "exec" {
                    call["command"].as_str().unwrap_or_default().to_owned()
                } else {
                    serde_json::to_string_pretty(call.get("input").unwrap_or(call))
                        .unwrap_or_default()
                };
                let copy = input.clone();
                body = body.child(
                    column()
                        .rounded_lg()
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgb(0x292929))
                        .child(
                            row()
                                .px_3()
                                .py_1()
                                .bg(rgb(0x191919))
                                .child(
                                    label(if kind == "exec" {
                                        crate::localization::text(
                                            "settings-diagnostics_pane_command",
                                            cx,
                                        )
                                    } else {
                                        crate::localization::text("usage-usage_dashboard_input", cx)
                                    })
                                    .text_size(px(10.)),
                                )
                                .child(div().flex_1())
                                .child(
                                    control(
                                        SharedString::from(format!("copy-{key}")),
                                        tr(cx, msg::chat::selection_menu_copy),
                                    )
                                    .h(px(24.))
                                    .text_size(px(10.))
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                copy.clone(),
                                            ))
                                        },
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .p_3()
                                .font_family("Geist Mono")
                                .text_size(px(11.))
                                .line_height(px(19.))
                                .bg(rgb(0x111111))
                                .child(input),
                        ),
                );
                if matches!(kind, "readFile" | "writeFile" | "editFile" | "applyPatch") {
                    if let Some(path) = call["path"].as_str() {
                        let path = path.to_owned();
                        body = body.child(
                            control(
                                SharedString::from(format!("open-tool-file-{key}")),
                                tr(cx, msg::native::open_in_workspace),
                            )
                            .child(icon("alt-arrow-right").size(px(12.)))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if this.file_dirty(cx) {
                                        this.error = Some(
                                        "Save or discard your edits before opening another file."
                                            .into(),
                                    );
                                        cx.notify();
                                        return;
                                    }
                                    this.right_open = true;
                                    this.right_tab = "files".into();
                                    this.open_entry(json!({"path":path,"kind":"file"}), cx);
                                },
                            )),
                        );
                    }
                }
                body = body.child(
                    column()
                        .gap_2()
                        .child(label(tr(cx, msg::usage::usage_dashboard_output)).text_size(px(10.)))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(20.))
                                .text_color(rgb(if failed { 0xe49a91 } else { 0xa3a3a3 }))
                                .child(
                                    part["output"]
                                        .as_str()
                                        .unwrap_or(if resolved {
                                            "Tool completed."
                                        } else {
                                            "Waiting for tool output…"
                                        })
                                        .to_owned(),
                                ),
                        ),
                );
            }
            if resolved && part["outputBytes"].as_u64().is_some() && !part["outputRef"].is_string()
            {
                body = body.child(
                    label(tr(
                        cx,
                        msg::native::detailed_output_is_unavailable_for_this_result,
                    ))
                    .text_size(px(10.)),
                );
            }
            if let Some(reference) = part["outputRef"].as_str() {
                body = body.child(self.tool_result_control(reference, "Full output", cx));
            }
            if let Some(reference) = part["diffRef"].as_str() {
                body = body.child(self.tool_result_control(reference, "File diff", cx));
            }
            view = view.child(body);
        }
        view.into_any_element()
    }
}

/// Dispatch metadata rendered consistently in native and browser transcripts:
/// a centered divider naming the old and new model, with a quiet caption.
pub fn agent_switch_notice(
    from: &zuse_model::AgentIdentity,
    to: &zuse_model::AgentIdentity,
    color: Hsla,
) -> Div {
    let rule = || {
        div()
            .flex_1()
            .min_w(px(16.))
            .h(px(1.))
            .bg(color.opacity(0.18))
    };
    let agent = |identity: &zuse_model::AgentIdentity| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(
                icon(crate::shell::provider_icon(&String::from(identity.brand())))
                    .size(px(14.))
                    .text_color(color),
            )
            .child(identity.label())
    };
    div()
        .w_full()
        .min_w_0()
        .py(px(14.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(12.))
                .text_size(px(12.))
                .line_height(px(20.))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(color)
                .child(rule())
                .child(agent(from))
                .child(div().flex_none().text_color(color.opacity(0.6)).child("→"))
                .child(agent(to))
                .child(rule()),
        )
        .child(
            div()
                .text_size(px(11.))
                .line_height(px(16.))
                .text_color(color.opacity(0.6))
                .child("Model switched · context handed off"),
        )
}
