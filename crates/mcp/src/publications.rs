//! Explicit output selection; making a publication public is an account UI action.
use crate::{tools::ToolDef, zuse::Zuse};
use serde_json::{Value, json};
use zuse_rpc::methods;

pub const LIST_PREVIEWS: &str = "list_previews";
pub const CONFIGURE_PREVIEW: &str = "configure_preview";
pub const PUBLISH: &str = "publish_output";
pub const LIST: &str = "list_publications";
pub const UNPUBLISH: &str = "unpublish_output";

pub async fn call(zuse: &Zuse, name: &str, args: Value) -> anyhow::Result<Value> {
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
        _ => methods::UNPUBLISH_OUTPUT,
    };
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
            description: "Publish an explicitly selected file or built output directory from this cloud checkout as a private durable URL. Build first. selectedPath must be a relative file/directory, never the checkout root. Secrets, hidden files and build metadata are excluded. Supply a publicationId and requestId (stable unique UUIDs); retry an interrupted upload with the same IDs. Reuse publicationId with a new requestId to replace its version. Public visibility requires the user to use account sharing controls. Returns publication URL, revision and visibility.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["selectedPath","publicationId","requestId","name"],"properties":{"selectedPath":{"type":"string"},"publicationId":{"type":"string","format":"uuid"},"requestId":{"type":"string","format":"uuid"},"name":{"type":"string"}}}),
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
    ]
}
