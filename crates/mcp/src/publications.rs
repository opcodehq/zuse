//! Explicit output selection; making a publication public is an account UI action.
use crate::tools::ToolDef;
use serde_json::json;
pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: "list_previews",
            description: "List discovered apps on this cloud checkout with service IDs and preview URLs, plus the current settings revision and saved startup commands. Use its top-level revision as expectedRevision when configuring a preview restart command.",
            input_schema: json!({"type":"object","additionalProperties":false,"properties":{}}),
        },
        ToolDef {
            name: "configure_preview",
            description: "Save an explicit startup command for a discovered cloud preview so it restarts after this computer wakes. Supply serviceId, startCommand, relativeCwd (relative checkout directory, or .), expectedRevision and a stable UUID requestId. Never infer or replay terminal history; only configure a command explicitly chosen for this app. Call list_previews first and use its top-level revision as expectedRevision. Returns the configured service and its revision.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["serviceId","startCommand","relativeCwd","expectedRevision","requestId"],"properties":{"serviceId":{"type":"string"},"startCommand":{"type":"string"},"relativeCwd":{"type":"string"},"expectedRevision":{"type":"integer"},"requestId":{"type":"string","format":"uuid"}}}),
        },
        ToolDef {
            name: "publish_output",
            description: "Publish an explicitly selected file or built output directory from this cloud checkout as a private durable URL. Build first. selectedPath must be a relative file/directory, never the checkout root. Secrets, hidden files and build metadata are excluded. Supply a publicationId and requestId (stable unique UUIDs); retry an interrupted upload with the same IDs. Reuse publicationId with a new requestId to replace its version. Public visibility requires the user to use account sharing controls. Returns publication URL, revision and visibility.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["selectedPath","publicationId","requestId","name"],"properties":{"selectedPath":{"type":"string"},"publicationId":{"type":"string","format":"uuid"},"requestId":{"type":"string","format":"uuid"},"name":{"type":"string"}}}),
        },
        ToolDef {
            name: "list_publications",
            description: "List durable publications on this cloud computer, including their URLs, visibility and revisions.",
            input_schema: json!({"type":"object","additionalProperties":false,"properties":{}}),
        },
        ToolDef {
            name: "unpublish_output",
            description: "Unpublish an output from this cloud computer so its URL stops serving. Supply its current revision from list_publications and a stable requestId for retries.",
            input_schema: json!({"type":"object","additionalProperties":false,"required":["publicationId","requestId","expectedRevision"],"properties":{"publicationId":{"type":"string","format":"uuid"},"requestId":{"type":"string","format":"uuid"},"expectedRevision":{"type":"integer"}}}),
        },
    ]
}
