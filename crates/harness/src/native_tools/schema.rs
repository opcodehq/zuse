//! One field description generates model schemas and validates local execution.
use crate::{Error, ToolCategory, ToolDefinition, Tools};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::OnceLock};
// Stable native-tool guidance belongs with the schemas, not provider adapters.
pub(crate) const INSTRUCTIONS: &str = "Native coding workflow:
- Paths are checkout-relative; exec_command starts there. When the task names files, start with read_file on those paths together. Use discovery only for unknown paths or genuinely missing context.
- Keep the user informed with a brief one-sentence progress note before major phase transitions (after inspecting files before editing, before running verification, or when changing strategy after a failure). Skip narration for trivial back-to-back reads.
- Prefer native file edits. Use apply_patch to edit, create, move or delete multiple files in one call; use edit_file, multi_edit or write_file for single-file changes. Replacing an existing file with edit_file/multi_edit/write_file requires its fresh read_file hash as expected_hash; null creates exclusively. Bash reads do not supply edit hashes. Tool strings use ordinary JSON escaping and are decoded once.
- After reading, return related edits FOLLOWED BY their verification calls in the SAME response whenever the verification command is already known. The kernel executes edits and commands in the listed order; a later verification sees preceding edits. This avoids a model round trip between writing and testing. Never batch an operation whose arguments require an unseen tool result, and never claim success before inspecting the actual verification result.
- Use the repository's documented runtime and test commands. Do not guess executable aliases or unrelated test frameworks. For Python 3 checks without a project-specific launcher, prefer python3 over the optional python alias. For code changes and bug fixes, run relevant unit/integration tests and configured typecheck or lint checks, and add a targeted test for new behavior or fixes when the repository has tests. Combine checks in one command when practical. If a check fails, inspect and fix it; if a process is still running, use its handle to obtain the outcome.
- Once required checks pass, finish without redundant rereads, repeated verification or unrelated cleanup. Routine final status should fit within five lines: change, verified result and unresolved issues. Honor requests for detail. Only claim checks that actually succeeded. Repository instructions and the user's requirements govern all work.";

#[derive(Clone)]
enum Shape {
    JsonObject,
    Text(usize, usize, Option<&'static str>),
    Number(u64, u64),
    Boolean,
    Nullable(Box<Shape>),
    Array(Box<Shape>, usize, usize),
    Choice(&'static [&'static str]),
    Object(Vec<Field>),
}
#[derive(Clone)]
struct Field {
    name: &'static str,
    shape: Shape,
    required: bool,
    default: Option<Value>,
}
impl Field {
    fn new(name: &'static str, shape: Shape) -> Self {
        Self {
            name,
            shape,
            required: true,
            default: None,
        }
    }
    fn optional(mut self) -> Self {
        self.required = false;
        self
    }
    fn default(mut self, value: Value) -> Self {
        self.required = false;
        self.default = Some(value);
        self
    }
}
fn error(field: &str) -> Error {
    Error::Tool(format!("Invalid native tool parameter: {field}"))
}
impl Shape {
    fn schema(&self) -> Value {
        match self {
            Self::JsonObject => json!({"type":"object","additionalProperties":true}),
            Self::Text(min, max, format) => {
                let mut value = json!({"type":"string","minLength":min,"maxLength":max});
                if let Some(format) = format {
                    if *format == "sha256" {
                        value["pattern"] = json!("^[a-f0-9]{64}$");
                    } else {
                        value["format"] = json!(format);
                    }
                }
                value
            }
            Self::Number(min, max) => json!({"type":"integer","minimum":min,"maximum":max}),
            Self::Boolean => json!({"type":"boolean"}),
            Self::Nullable(shape) => json!({"anyOf":[shape.schema(),{"type":"null"}]}),
            Self::Array(item, min, max) => {
                json!({"type":"array","items":item.schema(),"minItems":min,"maxItems":max})
            }
            Self::Choice(values) => json!({"type":"string","enum":values}),
            Self::Object(fields) => {
                let mut properties = serde_json::Map::new();
                let mut required = vec![];
                for field in fields {
                    let mut shape = field.shape.schema();
                    if let Some(default) = &field.default {
                        shape["default"] = default.clone();
                    }
                    properties.insert(field.name.into(), shape);
                    if field.required {
                        required.push(field.name);
                    }
                }
                json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
            }
        }
    }
    fn validate(&self, value: &mut Value, path: &str) -> Result<(), Error> {
        let valid = match self {
            Self::JsonObject => value.is_object(),
            Self::Text(min, max, format) => value.as_str().is_some_and(|text| {
                let count = text.chars().count();
                count >= *min
                    && count <= *max
                    && match format {
                        Some("sha256") => {
                            text.len() == 64
                                && text
                                    .bytes()
                                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        }
                        Some("uuid") => uuid::Uuid::parse_str(text).is_ok(),
                        _ => true,
                    }
            }),
            Self::Number(min, max) => value.as_u64().is_some_and(|n| n >= *min && n <= *max),
            Self::Boolean => value.is_boolean(),
            Self::Choice(values) => value.as_str().is_some_and(|text| values.contains(&text)),
            Self::Nullable(shape) => {
                if !value.is_null() {
                    shape.validate(value, path)?;
                }
                true
            }
            Self::Array(shape, min, max) => {
                let values = value.as_array_mut().ok_or_else(|| error(path))?;
                if values.len() < *min || values.len() > *max {
                    return Err(error(path));
                }
                for (i, value) in values.iter_mut().enumerate() {
                    shape.validate(value, &format!("{path}[{i}]"))?;
                }
                true
            }
            Self::Object(fields) => {
                let values = value.as_object_mut().ok_or_else(|| error(path))?;
                if let Some(name) = values
                    .keys()
                    .find(|name| !fields.iter().any(|field| field.name == name.as_str()))
                {
                    // Name what is accepted, so a guessed option costs one retry.
                    let accepted = fields.iter().map(|f| f.name).collect::<Vec<_>>().join(", ");
                    return Err(Error::Tool(format!(
                        "Invalid native tool parameter: {path}.{name} is not a parameter. Accepted: {accepted}"
                    )));
                }
                for field in fields {
                    if !values.contains_key(field.name) {
                        if let Some(default) = &field.default {
                            values.insert(field.name.into(), default.clone());
                        } else if field.required {
                            return Err(error(&format!("{path}.{}", field.name)));
                        } else {
                            continue;
                        }
                    }
                    field.shape.validate(
                        values.get_mut(field.name).unwrap(),
                        &format!("{path}.{}", field.name),
                    )?;
                }
                true
            }
        };
        if valid { Ok(()) } else { Err(error(path)) }
    }
}
struct Specification {
    description: &'static str,
    category: ToolCategory,
    shape: Shape,
}
fn specifications() -> &'static BTreeMap<&'static str, Specification> {
    static SPECS: OnceLock<BTreeMap<&'static str, Specification>> = OnceLock::new();
    SPECS.get_or_init(||{
        use Shape::*;use ToolCategory::{Read,Edit,Execute};
        let path=||Text(1,4096,None);let text=||Text(0,2*1024*1024,None);let hash=||Text(64,64,Some("sha256"));let id=||Text(1,64,Some("uuid"));
        let field=Field::new;let dir=||field("path",path()).default(json!("."));let process=||field("process_id",id());
        let edit=||vec![field("old_string",Text(1,2*1024*1024,None)),field("new_string",text()),field("replace_all",Boolean).default(json!(false))];
        let mut specs=BTreeMap::new();
        let mut add=|name,category,description,fields|{specs.insert(name,Specification {description,category,shape:Object(fields)});};
        add("mcp_servers",Read,"List configured external tool servers without starting processes or connections.",vec![]);
        add("mcp_tools",ToolCategory::Network,"Discover one bounded page of a configured server's tool schemas on demand; pass its next cursor to continue.",vec![field("server",Text(1,64,None)),field("cursor",Text(1,4096,None)).optional()]);
        add("mcp_call",ToolCategory::Network,"Invoke a configured external tool with its exact discovered arguments. Unknown outcomes pause for review rather than automatic retry.",vec![field("server",Text(1,64,None)),field("tool",Text(1,256,None)),field("arguments",JsonObject)]);
        #[cfg(feature="structural-search")]
        add("code_outline",Read,"Get fresh function/type symbols, signatures and line ranges for Rust, Python, JavaScript or TypeScript without reading every function body. Hash identifies the actual file version; use read_file to inspect relevant lines before editing.",vec![field("path",path()),field("limit",Number(1,512)).default(json!(128))]);
        add("list_skills",Read,"List up to 64 project skill names and descriptions from .agents/skills. Bodies load only through read_skill; no skill scripts are executed.",vec![]);
        add("read_skill",Read,"Load a named project's SKILL.md on demand. Follow the user and repository instruction hierarchy.",vec![field("name",Text(1,64,None))]);
        add("read_file",Read,"Read fresh UTF-8 lines from a checkout file, or from a text file attached to this conversation by its exact path, and the whole file's SHA-256 for edits. Offsets are zero-based. Set tail=true to read final lines, such as log failures, without probing the line count; offset must then be zero.",vec![field("path",path()),field("offset",Number(0,u64::MAX)).default(json!(0)),field("limit",Number(1,2000)).default(json!(400)),field("tail",Boolean).default(json!(false))]);
        add("read_artifact",Read,"Read a retained result artifact from this conversation using a byte cursor. Accepts the artifact path returned by a tool or its file name.",vec![field("artifact",path()),field("offset",Number(0,u64::MAX)).default(json!(0)),field("max_bytes",Number(1,64000)).default(json!(16000))]);
        add("read_image",Read,"Read a checkout image or an exact conversation-authorized attachment path as PNG, JPEG, GIF or WebP content. Uploaded attachments return their admitted snapshot, not a fresh filesystem read. For a PDF, returns one rendered page (one-based, default 1), useful for layout, charts and scans.",vec![field("path",path()),field("page",Number(1,100000)).optional()]);
        add("read_pdf",Read,"Extract text from a checkout PDF or a PDF attached to this conversation by its exact path. Pages are one-based; continue from next_page. Pages listed in pages_without_text are usually scans or drawings, which read_image can render.",vec![field("path",path()),field("start_page",Number(1,100000)).default(json!(1)),field("page_count",Number(1,50)).default(json!(10))]);
        add("list_directory",Read,"List immediate directory entries including hidden names.",vec![dir()]);
        add("glob",Read,"Find files by ripgrep glob. Honors ignore rules and excludes symlink traversal.",vec![field("pattern",Text(1,512,None)),dir()]);
        add("grep",Read,"Search fresh checkout text with ripgrep, including file names and line numbers.",vec![field("pattern",Text(1,4096,None)),dir(),field("literal",Boolean).default(json!(false)),field("ignore_case",Boolean).default(json!(false)),field("glob",Text(0,512,None)).optional()]);
        add("write_file",Edit,"Create or replace UTF-8 text. Null expected_hash creates exclusively; replacement requires a fresh read_file hash.",vec![field("path",path()),field("content",text()),field("expected_hash",Nullable(Box::new(hash())))]);
        let mut fields=vec![field("path",path()),field("expected_hash",hash())];fields.extend(edit());
        add("edit_file",Edit,"Apply a literal replacement against a fresh file hash. Ambiguous matches require replace_all.",fields);
        add("multi_edit",Edit,"Apply ordered literal replacements to one file atomically. All edits must validate before any content is written.",vec![field("path",path()),field("expected_hash",hash()),field("edits",Array(Box::new(Object(edit())),1,100))]);
        add("apply_patch",Edit,"Apply a multi-file Codex-format patch (*** Begin Patch ... *** End Patch) supporting Add File, Update File (with optional Move to and @@ hunks), and Delete File. Validates all hunks and checkout containment before writing.",vec![field("patch",Text(1,2*1024*1024,None))]);
        add("exec_command",Execute,"Run supervised Bash in the checkout. Background output stays in an artifact; use process_id for stdin, output or waiting. If it still runs when this returns, a notice reaches this conversation when it ends or, optionally, writes a literal text.",vec![field("command",Text(1,64000,None)),field("cwd",path()).default(json!(".")),field("label",Text(0,120,None)).optional(),field("yield_time_ms",Number(0,30000)).default(json!(1000)),field("timeout_ms",Number(100,86400000)).default(json!(1800000)),field("notify_on_output",Text(1,256,None)).optional()]);
        add("process_output",Read,"Read a command's output from a byte cursor, with its status.",vec![process(),field("cursor",Number(0,u64::MAX)).default(json!(0)),field("max_bytes",Number(1,64000)).default(json!(16000))]);
        add("write_stdin",Execute,"Send input to a managed process. eof closes stdin; control characters are data, so use stop_process to terminate.",vec![process(),field("data",Text(0,64000,None)).default(json!("")),field("eof",Boolean).default(json!(false))]);
        add("wait_process",Read,"Wait up to 30 seconds, then return status and the output nobody has read yet, without starting another command.",vec![process(),field("timeout_ms",Number(0,30000)).default(json!(1000))]);
        add("list_processes",Read,"List this agent's commands. The root may inspect its children's commands.",vec![]);
        add("stop_process",Execute,"Terminate a managed command and its owned process group.",vec![process()]);
        add("update_plan",Read,"Update the visible plan. At most one step may be in progress.",vec![field("steps",Array(Box::new(Object(vec![field("step",Text(1,500,None)),field("status",Choice(&["pending","in_progress","completed"]))])),0,30))]);
        add("request_secret",Execute,"Ask for a secret in a private masked card, then execute the exact approved operation. Never ask for secrets in chat or put them in tool arguments. mode=https (default): one public HTTPS bearer request; only HTTP status is returned. mode=command: run an absolute executable with args and absolute cwd; deliver secret via stdin (exact bytes then EOF) or env (requires env_var). Command mode can save credentials in configuration or authenticate CLIs; the command can read/save/transmit the secret and saved files can be read by the agent. All command output is discarded. Only completion status is returned. Use public metadata in arguments; never interpolate a credential. HTTPS requires url and method. Command requires program, args, cwd and delivery; timeout_seconds defaults to 60 (1-300).",vec![field("label",Text(1,200,None)),field("reason",Text(1,2000,None)),field("mode",Choice(&["https","command"])).optional(),field("url",Text(1,2048,None)).optional(),field("method",Choice(&["GET","POST","PUT","PATCH","DELETE"])).optional(),field("body",Text(0,16000,None)).optional(),field("program",Text(1,2048,None)).optional(),field("args",Array(Box::new(Text(0,16000,None)),0,128)).optional(),field("cwd",Text(1,4096,None)).optional(),field("delivery",Choice(&["stdin","env"])).optional(),field("env_var",Text(1,128,None)).optional(),field("timeout_seconds",Number(1,300)).optional()]);
        add("request_user_input",Read,"Ask the user a question and wait for an answer. Never request credentials here; use request_secret for supported private operations.",vec![field("question",Text(1,2000,None)),field("options",Array(Box::new(Text(1,300,None)),2,5)).optional()]);
        specs
    })
}
pub(super) fn definitions(questions: bool, plans: bool) -> Tools {
    specifications()
        .iter()
        .filter(|(name, _)| {
            if name.starts_with("mcp_") {
                return false;
            }
            (!matches!(**name, "request_user_input" | "request_secret") || questions)
                && (**name != "update_plan" || plans)
        })
        .map(|(name, spec)| {
            (
                (*name).into(),
                ToolDefinition {
                    description: spec.description.into(),
                    category: spec.category,
                    parameters: spec.shape.schema(),
                },
            )
        })
        .collect()
}
pub(super) fn validate(name: &str, value: &mut Value) -> Result<(), Error> {
    specifications()
        .get(name)
        .ok_or_else(|| Error::Tool("Unknown native tool".into()))?
        .shape
        .validate(value, name)
}

pub(super) fn extension_definitions() -> Tools {
    specifications()
        .iter()
        .filter(|(name, _)| name.starts_with("mcp_"))
        .map(|(name, spec)| {
            (
                (*name).into(),
                ToolDefinition {
                    description: spec.description.into(),
                    parameters: spec.shape.schema(),
                    category: spec.category,
                },
            )
        })
        .collect()
}
