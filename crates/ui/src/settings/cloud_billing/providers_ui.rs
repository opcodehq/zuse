//! Hosted cloud integrations. A verified key is not a prepared cloud base.
use super::*;
use crate::icons;
use std::sync::Arc;

#[derive(rust_embed::RustEmbed)]
#[folder = "assets/cloud-providers/"]
struct Logos;

fn logo(slug: &str) -> AnyElement {
    let tile = div()
        .size(px(24.))
        .flex_none()
        .rounded(px(6.))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center();
    if slug
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && let Some(asset) = Logos::get(&format!("{slug}.png"))
    {
        let image = Arc::new(Image::from_bytes(ImageFormat::Png, asset.data.into_owned()));
        tile.child(img(image).size_full()).into_any_element()
    } else {
        tile.bg(s::frame_bg())
            .child(s::title_text(
                slug.chars().take(1).collect::<String>().to_uppercase(),
            ))
            .into_any_element()
    }
}
use serde::Deserialize;
use zuse_viewport::{cloud_settings::kit, input::TextInput, settings_style as s};

#[derive(Deserialize)]
struct Catalog {
    providers: Vec<Provider>,
    connections: Vec<Connection>,
}
#[derive(Clone, Deserialize)]
struct Provider {
    id: String,
    label: String,
    fields: Vec<Field>,
}
#[derive(Clone, Deserialize)]
struct Field {
    name: String,
    secret: bool,
}
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    connection_id: String,
    provider: String,
    label: String,
    status: String,
    failure_code: Option<String>,
    fields: Value,
}
impl Connection {
    fn detail(&self) -> &'static str {
        match self.status.as_str() {
            "ready" => "Key verified · Computer creation not yet available",
            "verifying" => "Verifying credentials…",
            "failed" => match self.failure_code.as_deref() {
                Some("provider_credentials_rejected") => {
                    "Key rejected. Replace it with a valid API key."
                }
                Some("provider_rate_limited") => "Provider rate limit reached. Try again later.",
                _ => "Verification failed. Check your provider account and key.",
            },
            _ => "Unavailable",
        }
    }
}

#[derive(Default)]
pub(super) struct Integrations {
    expanded: bool,
    loaded: bool,
    catalog: Option<Catalog>,
    task: Option<Task<()>>,
    poll: Option<Task<()>>,
    polls_left: u8,
    editor: Option<Editor>,
    error: Option<&'static str>,
}

enum Editor {
    Credentials {
        provider: Provider,
        connection: Option<Connection>,
        inputs: Vec<Entity<TextInput>>,
    },
    Remove(Connection),
}

fn message(error: &str) -> &'static str {
    if error.contains("provider_connection_in_use") {
        "Delete the computers using this connection before removing it."
    } else if error.contains("provider_connection_rate_limited") {
        "Wait a moment before replacing this key again."
    } else if error.contains("provider_connection_limit") {
        "Remove an unused connection before adding another."
    } else if error.contains("workspace_access_denied") || error.contains("admin_required") {
        "Ask a workspace admin to manage cloud integrations."
    } else {
        "Could not update cloud integrations. Refresh to check the connection."
    }
}

impl CloudBillingPage {
    pub(super) fn sync_integrations(&mut self, cx: &mut Context<Self>) {
        if self.view != CloudView::Overview {
            self.integrations.editor = None;
            self.integrations.poll = None;
            self.integrations.expanded = false;
            self.integrations.loaded = false;
        } else if !self.integrations.loaded && self.owner.is_some() {
            self.integration_request(json!({"action":"list"}), cx);
        }
    }

    fn integration_request(&mut self, params: Value, cx: &mut Context<Self>) {
        let Some(owner) = self.owner.clone() else {
            return;
        };
        if self.integrations.task.is_some()
            || active_owner(self.state.read(cx)).as_ref() != Some(&owner)
        {
            return;
        }
        let Some(engine) = crate::computers::local_engine(cx) else {
            return;
        };
        let read = params["action"] == "list";
        // A stale verification must not keep an inactive settings window polling forever.
        if self.integrations.poll.is_none() {
            self.integrations.polls_left = 24;
        }
        self.integrations.loaded = true;
        self.integrations.poll = None;
        self.integrations.error = None;
        let expected = owner.clone();
        let job = gpui_tokio::Tokio::spawn(cx, async move {
            engine
                .client()
                .call_scoped(
                    methods::CLOUD_PROVIDER_CONNECTIONS,
                    request_params(&expected, params),
                )
                .await
        });
        self.integrations.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.integrations.task = None;
                if active_owner(this.state.read(cx)).as_ref() != Some(&owner)
                    || this.owner.as_ref() != Some(&owner)
                {
                    return;
                }
                match result {
                    Ok(Ok(value)) if bound(&value, &owner) => {
                        if !read {
                            this.integration_request(json!({"action":"list"}), cx);
                            return;
                        }
                        match serde_json::from_value::<Catalog>(value["data"].clone()) {
                            Ok(catalog) => {
                                let pending =
                                    catalog.connections.iter().any(|c| c.status == "verifying");
                                this.integrations.catalog = Some(catalog);
                                if pending
                                    && this.integrations.polls_left > 0
                                    && this.integrations.expanded
                                    && this.view == CloudView::Overview
                                    && this.integrations.editor.is_none()
                                {
                                    this.integrations.polls_left -= 1;
                                    this.integrations.poll =
                                        Some(cx.spawn(async move |this, cx| {
                                            cx.background_executor()
                                                .timer(std::time::Duration::from_secs(5))
                                                .await;
                                            let _ = this.update(cx, |this, cx| {
                                                this.integration_request(
                                                    json!({"action":"list"}),
                                                    cx,
                                                )
                                            });
                                        }));
                                }
                            }
                            Err(_) => this.integrations.catalog = None,
                        }
                    }
                    Ok(Err(error)) => {
                        let text = error.to_string();
                        if read && text.contains("cloud_provider_connections_missing") {
                            this.integrations.catalog = None;
                        } else {
                            this.integrations.error = Some(message(&text));
                        }
                    }
                    _ => {
                        this.integrations.error =
                            Some("Request interrupted. Refresh to check the connection.")
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn edit_credentials(
        &mut self,
        provider: &Provider,
        connection: Option<Connection>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.integrations.task.is_some() {
            return;
        }
        self.integrations.poll = None;
        self.integrations.error = None;
        let inputs = provider
            .fields
            .iter()
            .map(|field| {
                let label = if field.name == "api_key" {
                    "API key".to_owned()
                } else {
                    field.name.replace('_', " ")
                };
                let input = cx.new(|cx| {
                    if field.secret {
                        TextInput::password(&label, window, cx)
                    } else {
                        TextInput::new(&label, window, cx)
                    }
                });
                cx.observe(&input, |_, _, cx| cx.notify()).detach();
                input
            })
            .collect();
        self.integrations.editor = Some(Editor::Credentials {
            provider: provider.clone(),
            connection,
            inputs,
        });
        cx.notify();
    }

    fn submit_integration(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.integrations.editor else {
            return;
        };
        let params = match editor {
            Editor::Remove(c) => json!({"action":"remove", "connectionId":c.connection_id}),
            Editor::Credentials {
                provider,
                connection,
                inputs,
            } => {
                let mut fields = connection
                    .as_ref()
                    .and_then(|c| c.fields.as_object())
                    .cloned()
                    .unwrap_or_default();
                for (field, input) in provider.fields.iter().zip(inputs) {
                    let value = input.read(cx).value(cx).trim().to_owned();
                    if value.is_empty() {
                        return;
                    }
                    fields.insert(field.name.clone(), Value::String(value));
                }
                match connection {
                    Some(c) => {
                        json!({"action":"rotate", "connectionId":c.connection_id, "body":{"fields":fields}})
                    }
                    None => {
                        json!({"action":"create", "body":{"provider":provider.id,"label":provider.label,"fields":fields}})
                    }
                }
            }
        };
        self.integrations.editor = None;
        self.integration_request(params, cx);
    }

    pub(super) fn integrations_card(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.view != CloudView::Overview {
            return None;
        }
        let catalog = self.integrations.catalog.as_ref()?;
        let open = self.integrations.expanded;
        let busy = self.integrations.task.is_some();
        let disclosure = div()
            .id("cloud-advanced")
            .role(Role::Button)
            .tab_index(0)
            .aria_label("Advanced cloud providers")
            .aria_expanded(open)
            .cursor_pointer()
            .child(s::header_with_action(
                "Advanced",
                "Cloud providers",
                Some(
                    icons::icon(if open {
                        icons::ALT_ARROW_DOWN
                    } else {
                        icons::ALT_ARROW_RIGHT
                    })
                    .size(px(14.))
                    .into_any_element(),
                ),
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.integrations.expanded = !this.integrations.expanded;
                this.integrations.editor = None;
                this.integrations.poll = None;
                if this.integrations.expanded
                    && this
                        .integrations
                        .catalog
                        .as_ref()
                        .is_some_and(|c| c.connections.iter().any(|c| c.status == "verifying"))
                {
                    this.integration_request(json!({"action":"list"}), cx);
                }
                cx.notify();
            }));
        let frame = s::frame().mt(px(kit::SECTION_GAP)).child(disclosure);
        if !open {
            return Some(frame);
        }
        let mut card = div().flex().flex_col();
        if let Some(editor) = &self.integrations.editor {
            let (title, detail, submit, enabled) = match editor {
                Editor::Remove(c) => (
                    format!("Remove {}?", c.label),
                    "Zuse will forget the stored key. This does not close your provider account.",
                    "Remove",
                    true,
                ),
                Editor::Credentials {
                    provider,
                    connection,
                    inputs,
                } => (
                    provider.label.clone(),
                    "Your key is encrypted. Verifying it won’t start a computer.",
                    if connection.is_some() {
                        "Replace key"
                    } else {
                        "Connect"
                    },
                    !inputs.is_empty()
                        && inputs
                            .iter()
                            .all(|i| !i.read(cx).value(cx).trim().is_empty()),
                ),
            };
            let slug = match editor {
                Editor::Remove(c) => &c.provider,
                Editor::Credentials { provider, .. } => &provider.id,
            };
            card = card.child(kit::row_item(true, Some(logo(slug)), title, detail, None));
            if let Editor::Credentials { inputs, .. } = editor {
                for input in inputs {
                    card = card.child(
                        s::row(false).child(s::field().flex_1().px(px(10.)).child(input.clone())),
                    );
                }
            }
            card = card.child(
                s::row(false)
                    .justify_end()
                    .gap(px(8.))
                    .child(s::button("provider-cancel", "Cancel").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.integrations.editor = None;
                            this.integration_request(json!({"action":"list"}), cx);
                        },
                    )))
                    .child(
                        kit::primary_button("provider-submit", submit, enabled)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_integration(cx))),
                    ),
            );
        } else {
            let mut first = true;
            for (i, c) in catalog.connections.iter().enumerate() {
                let mut actions = div().flex().gap(px(8.));
                if let Some(p) = catalog.providers.iter().find(|p| p.id == c.provider) {
                    let (p, c) = (p.clone(), c.clone());
                    actions =
                        actions.child(s::button(("provider-rotate", i), "Replace key").on_click(
                            cx.listener(move |this, _, window, cx| {
                                this.edit_credentials(&p, Some(c.clone()), window, cx)
                            }),
                        ));
                }
                let remove = c.clone();
                actions = actions.child(s::button(("provider-remove", i), "Remove").on_click(
                    cx.listener(move |this, _, _, cx| {
                        if this.integrations.task.is_none() {
                            this.integrations.poll = None;
                            this.integrations.editor = Some(Editor::Remove(remove.clone()));
                            cx.notify();
                        }
                    }),
                ));
                card = card.child(kit::row_item(
                    first,
                    Some(logo(&c.provider)),
                    c.label.clone(),
                    c.detail(),
                    Some(actions.into_any_element()),
                ));
                first = false;
            }
            for (i, provider) in catalog.providers.iter().enumerate() {
                if catalog
                    .connections
                    .iter()
                    .any(|c| c.provider == provider.id)
                {
                    continue;
                }
                let p = provider.clone();
                let add = s::button(("provider-add", i), "Add").on_click(cx.listener(
                    move |this, _, window, cx| this.edit_credentials(&p, None, window, cx),
                ));
                card = card.child(kit::row_item(
                    first,
                    Some(logo(&provider.id)),
                    provider.label.clone(),
                    "",
                    Some(add.into_any_element()),
                ));
                first = false;
            }
            if self.integrations.error.is_some()
                || (self.integrations.polls_left == 0
                    && catalog.connections.iter().any(|c| c.status == "verifying"))
            {
                card = card.child(s::row(false).justify_end().child(
                    s::button("provider-refresh", "Refresh").on_click(cx.listener(
                        |this, _, _, cx| this.integration_request(json!({"action":"list"}), cx),
                    )),
                ));
            }
        }
        if let Some(error) = self.integrations.error {
            card = card.child(
                s::row(false).child(s::description_text(error).text_color(s::destructive_text())),
            );
        }
        Some(
            frame
                .child(s::card().child(card.when(busy, |v| v.opacity(0.65))))
                .child(
                    div()
                        .px(px(s::HEADER_PAD_X))
                        .py(px(8.))
                        .child(s::description_text(
                            "Use your own API key. Your provider bills you for compute.",
                        )),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{Catalog, json, message};
    #[test]
    fn verification_is_not_placement_readiness() {
        let catalog: Catalog = serde_json::from_value(json!({"providers":[{"id":"new-provider","label":"New provider","fields":[{"name":"api_key","required":true,"secret":true}]}],"connections":[{"connectionId":"pconn_1","provider":"new-provider","label":"Personal","fields":{},"status":"ready"}]})).unwrap();
        assert!(catalog.providers[0].fields[0].secret);
        assert!(
            catalog.connections[0]
                .detail()
                .contains("not yet available")
        );
        assert!(!message("internal: synthetic-secret").contains("synthetic-secret"));
    }
}
