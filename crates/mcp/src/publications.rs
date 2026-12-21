//! Explicit output selection. Publications start private; the agent makes
//! one public itself only when its audience cannot sign in to the account.
use crate::{tools::ToolDef, zuse::Zuse};
use serde_json::{Value, json};
use zuse_rpc::methods;

pub const LIST_PREVIEWS: &str = "list_previews";
pub const CONFIGURE_PREVIEW: &str = "configure_preview";
pub const PUBLISH: &str = "publish_output";
pub const LIST: &str = "list_publications";
pub const UNPUBLISH: &str = "unpublish_output";
pub const SET_VISIBILITY: &str = "set_output_visibility";

pub async fn call(zuse: &Zuse, name: &str, mut args: Value) -> anyhow::Result<Value> {
    let method = match name {
        LIST_PREVIEWS => {
            let mut settings = zuse.call_once(methods::LIST_PREVIEWS, json!({})).await?;
            let live = zuse
                .snapshot(
                    methods::WATCH_PREVIEWS,
                    json!({"chatId":zuse.origin().chat_id}),
                )
                .await?;
            settings["discovered"] = live["services"].clone();
            return Ok(settings);
        }
        CONFIGURE_PREVIEW => methods::CONFIGURE_PREVIEW,
        PUBLISH => methods::PUBLISH_OUTPUT,
        LIST => methods::LIST_PUBLICATIONS,
        SET_VISIBILITY => methods::SET_OUTPUT_VISIBILITY,
        _ => methods::UNPUBLISH_OUTPUT,
    };
    // The computer names the Intern behind a visibility change from its chat.
    if matches!(name, PUBLISH | SET_VISIBILITY)
        && let (Some(object), Some(chat)) = (args.as_object_mut(), zuse.origin().chat_id.as_ref())
    {
        object
            .entry("chatId")
            .or_insert_with(|| Value::String(chat.clone()));
    }
    zuse.call_once(method, args).await
}

pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: LIST_PREVIEWS,
            description: "List discovered apps on this cloud checkout with service IDs and preview URLs, plus the current settings revision and saved startup commands. Use its top-level revision as expectedRevision when configuring a preview restart command.",
            input_schema: json!({"type":"object","additionalProperties":false,"properties":{}}),
        },
        ToolDef {
            name: CONFIGURE_PREVIEW,
            description: "Save an explicit startup command for a discovered cloud preview so it restarts after this computer wakes. Supply serviceId, startCommand, relativeCwd (relative checkout directory, or .), expectedRevision and a stable UUID requestId. Never infer or replay terminal history; only configure a command explicitly chosen for this app. Call list_previews first and use its top-level revision as expectedRevision. Returns the configured service and its revision.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["serviceId","startCommand","relativeCwd","expectedRevision","requestId"],"properties":{"serviceId":{"type":"string"},"startCommand":{"type":"string"},"relativeCwd":{"type":"string"},"expectedRevision":{"type":"integer"},"requestId":{"type":"string","format":"uuid"}}}),
        },
        ToolDef {
            name: PUBLISH,
            description: "Publish an explicitly selected file or built output directory from this cloud checkout as a durable URL. Build first. selectedPath must be a relative file/directory, never the checkout root. Secrets, hidden files and build metadata are excluded. Supply a publicationId and requestId (stable unique UUIDs); retry an interrupted upload with the same IDs. Reuse publicationId with a new requestId to replace its version (a public publication must be made private first, with set_output_visibility). visibility defaults to private: only people signed in to this account (or its team) can open it. Use public only when the link is for people who cannot sign in, such as a Slack message to people outside the team, or when someone asks for a public link; anyone with a public link can open it. Returns publication URL, revision and visibility.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["selectedPath","publicationId","requestId","name"],"properties":{"selectedPath":{"type":"string"},"publicationId":{"type":"string","format":"uuid"},"requestId":{"type":"string","format":"uuid"},"name":{"type":"string"},"visibility":{"type":"string","enum":["private","public"],"default":"private"}}}),
        },
        ToolDef {
            name: LIST,
            description: "List durable publications on this cloud computer, including their URLs, visibility and revisions.",
            input_schema: json!({"type":"object","additionalProperties":false,"properties":{}}),
        },
        ToolDef {
            name: UNPUBLISH,
            description: "Unpublish an output from this cloud computer so its URL stops serving. Supply its current revision from list_publications and a stable requestId for retries.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["publicationId","requestId","expectedRevision"],"properties":{"publicationId":{"type":"string","format":"uuid"},"requestId":{"type":"string","format":"uuid"},"expectedRevision":{"type":"integer"}}}),
        },
        ToolDef {
            name: SET_VISIBILITY,
            description: "Make a publication this cloud computer published public or private. Public means anyone with the link opens it without signing in: do it when you post the link to Slack (or anywhere) for people outside the team, or when someone asks for a public link. Otherwise keep it private, and make it private again once outside access is no longer needed. Only publications from this computer can be changed. Supply its current revision from list_publications as expectedRevision and a new UUID requestId (reuse it only to retry). Returns the publication with its new visibility and revision.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["publicationId","requestId","expectedRevision","visibility"],"properties":{"publicationId":{"type":"string","format":"uuid"},"requestId":{"type":"string","format":"uuid"},"expectedRevision":{"type":"integer"},"visibility":{"type":"string","enum":["private","public"]}}}),
        },
    ]
}
