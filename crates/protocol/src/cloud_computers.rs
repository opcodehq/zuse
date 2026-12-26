//! Provider-neutral cloud computers, preparation and versioned environments.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A computer's start that ended without a computer. Its row stays on
/// `provisioning`: this alone says that nothing is starting any more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RefusedStart<'a> {
    /// The start to ask for again (`CLOUD_ALLOCATION_RETRY`), while this
    /// person may.
    pub retry: Option<&'a str>,
    no_room: bool,
}
impl<'a> RefusedStart<'a> {
    /// The field of a workspace row that says so.
    pub const FIELD: &'static str = "allocationRecovery";
    pub fn of(row: &'a serde_json::Value) -> Option<Self> {
        let start = &row[Self::FIELD];
        (start["state"] == "rejected").then(|| Self {
            retry: start["operationId"]
                .as_str()
                .filter(|_| start["retryAvailable"] == true),
            no_room: start["reason"] == "no-computer",
        })
    }
    pub fn title(self) -> &'static str {
        if self.no_room {
            "No computer is available right now"
        } else {
            "The computer couldn't start"
        }
    }
    pub fn detail(self) -> &'static str {
        if self.no_room {
            "Try again in a few minutes. Your messages are kept."
        } else {
            "Try again. Your messages are kept."
        }
    }
}

/// Every provider, one row each: variant, wire slug, and the worker-only
/// environment variable holding its API key. Rows are only ever appended:
/// their order is the enum's order.
macro_rules! providers {
    ($($id:ident $slug:literal $key:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum ProviderId {
            $(#[serde(rename = $slug)] $id,)+
        }
        impl ProviderId {
            pub const ALL: [Self; [$($slug),+].len()] = [$(Self::$id),+];
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$id => $slug,)+ }
            }
            /// The worker-only environment variable holding this provider's
            /// API key. Every list of reserved or scrubbed provider
            /// credentials derives from it.
            pub fn api_key_env(self) -> &'static str {
                match self { $(Self::$id => $key,)+ }
            }
        }
    };
}
providers! {
    Boat "boat" "BOAT_API_KEY";
    Boxd "boxd" "BOXD_API_KEY";
    E2b "e2b" "E2B_API_KEY";
    Daytona "daytona" "DAYTONA_API_KEY";
    Prized "prized" "PRIZED_API_KEY";
    Instabox "instabox" "INSTABOX_API_KEY";
    Blaxel "blaxel" "BLAXEL_API_KEY";
    Morph "morph" "MORPH_API_KEY";
    Sprites "sprites" "SPRITES_TOKEN";
    Vercel "vercel" "VERCEL_SANDBOX_TOKEN";
}
impl ProviderId {
    pub fn is_api_key_env(name: &str) -> bool {
        Self::ALL.iter().any(|id| id.api_key_env() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentId {
    Claude,
    Codex,
    Grok,
    Antigravity,
}
impl AgentId {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Grok => "grok",
            Self::Antigravity => "antigravity",
        }
    }
    /// A login only the member who connected it may use: always that
    /// member's own connection in the workspace, never shared with the
    /// workspace or another member. Google's Antigravity terms require one
    /// user's sign-in to stay that user's.
    pub fn member_only(self) -> bool {
        self == Self::Antigravity
    }
    /// True for an agent id whose sign-in is [`Self::member_only`].
    pub fn member_only_id(agent: &str) -> bool {
        agent == Self::Antigravity.as_str()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ComputerSize {
    pub id: String,
    pub label: String,
    pub vcpus: u32,
    pub memory_mib: u32,
    pub disk_gib: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderCapabilities {
    pub id: ProviderId,
    pub configured: bool,
    pub managed_base_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_admission_version: Option<u32>,
    pub preserves_disk: bool,
    pub preserves_memory: bool,
    pub supports_snapshots: bool,
    pub supports_docker: bool,
    pub sizes: Vec<ComputerSize>,
    pub unavailable_reason: Option<String>,
}
impl ProviderCapabilities {
    pub fn can_create(&self) -> bool {
        self.configured && self.managed_base_ready && self.preserves_disk && !self.sizes.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreparationStage {
    Queued,
    Allocating,
    Enrolling,
    Repository,
    Environment,
    Credentials,
    Agent,
    Ready,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PreparationStepState {
    Running,
    Completed,
    Failed,
}

/// Guest preparation facts, bound to its admitted allocation and runtime credential.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimePreparationUpdate {
    pub operation_id: String,
    pub stage: PreparationStage,
    pub state: PreparationStepState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log: Option<PreparationLog>,
}

/// A repository step that failed only because the cloud computer could not
/// reach GitHub (DNS not ready, a dropped connection, GitHub 5xx/429). The
/// guest retries these itself; one still failing after that is shown with this
/// code instead of the GitHub-access failure, so nobody is sent to check
/// permissions that are fine.
pub const REPOSITORY_NETWORK_UNAVAILABLE: &str = "repository_network_unavailable";

/// The runtime could not start the chat's conversation on its coding agent
/// (the agent step). Reported once, only as a failure; the chat then shows
/// the failure instead of waiting in setup.
pub const AGENT_START_FAILED: &str = "agent_start_failed";

/// Whether git's (scrubbed) stderr describes a transient network failure
/// rather than an access, ref or repository problem. Access and missing-ref
/// answers always win: a 403 followed by a dropped connection is still a 403.
pub fn repository_network_failure(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    const PERMANENT: &[&str] = &[
        "repository not found",
        "authentication failed",
        "permission denied",
        "access denied",
        "couldn't find remote ref",
        "could not find remote ref",
        "not our ref",
        "invalid username or password",
        "returned error: 400",
        "returned error: 401",
        "returned error: 403",
        "returned error: 404",
    ];
    const TRANSIENT: &[&str] = &[
        "could not resolve host",
        "temporary failure in name resolution",
        "name or service not known",
        "failed to connect to",
        "connection refused",
        "connection reset",
        "connection timed out",
        "operation timed out",
        "network is unreachable",
        "no route to host",
        "ssl connection timeout",
        "tls handshake timeout",
        "gnutls_handshake() failed",
        "ssl_connect",
        "ssl_error_syscall",
        "early eof",
        "the remote end hung up unexpectedly",
        "rpc failed",
        "transfer closed with outstanding read data remaining",
        "http/2 stream",
        "returned error: 429",
        "returned error: 500",
        "returned error: 502",
        "returned error: 503",
        "returned error: 504",
    ];
    !PERMANENT.iter().any(|marker| text.contains(marker))
        && TRANSIENT.iter().any(|marker| text.contains(marker))
}

/// Private setup output. Debug deliberately reports sizes rather than content.
pub const MAX_PREPARATION_LOG_BYTES: usize = 16 * 1024;
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparationLog {
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
    pub truncated: bool,
}
impl std::fmt::Debug for PreparationLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparationLog")
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .field("success", &self.success)
            .field("truncated", &self.truncated)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComputerAction {
    Sleep,
    Resume,
    RestartRuntime,
    Recreate,
    Delete,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreparationProgress {
    pub operation_id: String,
    pub stage: PreparationStage,
    pub error_code: Option<String>,
    pub can_retry: bool,
    pub updated_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EnvironmentSource {
    Project,
    Repository,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SetupCommands {
    #[serde(default)]
    pub initialize: Option<String>,
    #[serde(default)]
    pub refresh: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct StartupService {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default = "default_service_timeout")]
    pub timeout_seconds: u32,
}
fn default_service_timeout() -> u32 {
    60
}
fn default_setup_timeout() -> u32 {
    900
}
fn version_one() -> u32 {
    1
}

/// Secret references are allowed; secret values are never recipe inputs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentRecipe {
    #[serde(default = "version_one")]
    pub version: u32,
    #[serde(default)]
    pub scripts: SetupCommands,
    #[serde(default)]
    pub startup: Vec<StartupService>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    #[serde(default)]
    pub secret_bindings: Vec<String>,
    #[serde(default = "default_setup_timeout")]
    pub setup_timeout_seconds: u32,
}
impl Default for EnvironmentRecipe {
    fn default() -> Self {
        Self {
            version: 1,
            scripts: SetupCommands::default(),
            startup: vec![],
            environment: BTreeMap::new(),
            secret_bindings: vec![],
            setup_timeout_seconds: default_setup_timeout(),
        }
    }
}
impl EnvironmentRecipe {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1
            || !(1..=3600).contains(&self.setup_timeout_seconds)
            || self.startup.len() > 16
            || self.environment.len() > 128
            || self.secret_bindings.len() > 64
        {
            return Err("invalid_environment_recipe");
        }
        let valid_command = |s: &str| !s.trim().is_empty() && s.len() <= 65536 && !s.contains('\0');
        if self
            .scripts
            .initialize
            .iter()
            .chain(self.scripts.refresh.iter())
            .any(|s| !valid_command(s))
        {
            return Err("invalid_environment_command");
        }
        let mut names = std::collections::BTreeSet::new();
        for service in &self.startup {
            if service.name.is_empty()
                || service.name.len() > 80
                || !service
                    .name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
                || !names.insert(&service.name)
                || !valid_command(&service.command)
                || !(1..=900).contains(&service.timeout_seconds)
                || service.port == Some(0)
            {
                return Err("invalid_startup_service");
            }
        }
        for (key, value) in &self.environment {
            if key.is_empty()
                || key.len() > 128
                || !key.bytes().enumerate().all(|(i, c)| {
                    c == b'_' || c.is_ascii_uppercase() || (i > 0 && c.is_ascii_digit())
                })
                || value.len() > 8192
                || value.contains('\0')
                || [
                    "TOKEN",
                    "SECRET",
                    "PASSWORD",
                    "PRIVATE",
                    "CREDENTIAL",
                    "API_KEY",
                ]
                .iter()
                .any(|s| key.contains(s))
            {
                return Err("environment_secret_binding_required");
            }
        }
        if self.secret_bindings.iter().any(|s| {
            s.is_empty()
                || s.len() > 200
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        }) {
            return Err("invalid_secret_binding");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentVersion {
    pub project_id: String,
    pub revision: i64,
    pub source: EnvironmentSource,
    pub recipe: EnvironmentRecipe,
    pub created_at: i64,
    /// Whether the caller may change it: owners, admins and developers in a
    /// workspace; always in a personal account.
    #[serde(default = "machine_editable")]
    pub can_edit: bool,
    /// Earlier saves, newest first, with their recipes so any can be saved
    /// again as a new version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<EnvironmentHistoryEntry>,
}

/// One saved version of a repository's environment.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentHistoryEntry {
    pub revision: i64,
    pub created_at: i64,
    pub source: EnvironmentSource,
    pub recipe: EnvironmentRecipe,
}

impl EnvironmentRecipe {
    /// "Install · 2 services · 3 variables", or "Empty".
    pub fn summary(&self) -> String {
        let mut parts = vec![];
        if self.scripts.initialize.is_some() {
            parts.push("Install".to_owned());
        }
        if self.scripts.refresh.is_some() {
            parts.push("Refresh".to_owned());
        }
        let count = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        parts.extend(count(self.startup.len(), "service", "services"));
        parts.extend(count(
            self.environment.len() + self.secret_bindings.len(),
            "variable",
            "variables",
        ));
        if parts.is_empty() {
            "Empty".into()
        } else {
            parts.join(" · ")
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveEnvironment {
    pub expected_revision: i64,
    pub recipe: EnvironmentRecipe,
}

/// One account's machine: what every cloud computer for this account has
/// before any repository is checked out. Built into the account's image, so
/// nothing here may be a secret; secrets stay in the secret store.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineRecipe {
    #[serde(default = "version_one")]
    pub version: u32,
    /// Runs once per image build as `zuse` with sudo: apt packages, tool
    /// installs (bun, pnpm, uv…), global packages, warming package stores.
    #[serde(default)]
    pub setup_script: String,
    /// Skills copied into every agent's skills directory.
    #[serde(default)]
    pub skills: Vec<MachineSkill>,
    /// User-level instructions given to every agent (AGENTS.md / CLAUDE.md).
    #[serde(default)]
    pub instructions: String,
    /// Small text files placed under the home directory (.gitconfig, .npmrc…).
    #[serde(default)]
    pub files: Vec<MachineFile>,
    #[serde(default = "default_machine_timeout")]
    pub setup_timeout_seconds: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineSkill {
    pub name: String,
    /// The skill's SKILL.md.
    pub content: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineFile {
    /// Relative to the home directory, e.g. `.gitconfig`.
    pub path: String,
    pub content: String,
}

fn default_machine_timeout() -> u32 {
    1800
}

impl Default for MachineRecipe {
    fn default() -> Self {
        Self {
            version: 1,
            setup_script: String::new(),
            skills: vec![],
            instructions: String::new(),
            files: vec![],
            setup_timeout_seconds: default_machine_timeout(),
        }
    }
}

/// Home paths a recipe may never write: credentials, runtime state and the
/// agents' own login stores.
const MACHINE_PROTECTED: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".zuse-data",
    ".zuse",
    ".config/zuse",
    ".codex/auth.json",
    ".claude/.credentials.json",
    ".claude.json",
    ".gemini/antigravity-cli",
    ".aws",
    ".docker",
    ".kube",
    ".netrc",
    ".git-credentials",
    ".npmrc.token",
];
const MACHINE_TEXT_LIMIT: usize = 64 * 1024;

impl MachineRecipe {
    /// True when the recipe adds nothing; such accounts use the shared base.
    pub fn is_empty(&self) -> bool {
        self.setup_script.trim().is_empty()
            && self.skills.is_empty()
            && self.instructions.trim().is_empty()
            && self.files.is_empty()
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != 1 || !(60..=3600).contains(&self.setup_timeout_seconds) {
            return Err("invalid_machine_recipe");
        }
        if self.setup_script.len() > MACHINE_TEXT_LIMIT
            || self.instructions.len() > MACHINE_TEXT_LIMIT
        {
            return Err("machine_recipe_text_too_large");
        }
        if self.skills.len() > 64 || self.files.len() > 32 {
            return Err("machine_recipe_too_many_entries");
        }
        let mut names = std::collections::BTreeSet::new();
        for skill in &self.skills {
            let valid = !skill.name.is_empty()
                && skill.name.len() <= 64
                && skill.name.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                })
                && !skill.name.starts_with('-');
            if !valid
                || skill.content.len() > MACHINE_TEXT_LIMIT
                || !names.insert(skill.name.as_str())
            {
                return Err("invalid_machine_skill");
            }
        }
        let mut paths = std::collections::BTreeSet::new();
        for file in &self.files {
            let path = file.path.trim_start_matches("./");
            let segments: Vec<&str> = path.split('/').collect();
            let valid = !path.is_empty()
                && path.len() <= 200
                && !path.starts_with('/')
                && segments
                    .iter()
                    .all(|s| !s.is_empty() && *s != "." && *s != "..")
                && path.bytes().all(|b| b.is_ascii_graphic())
                && !MACHINE_PROTECTED
                    .iter()
                    .any(|p| path == *p || path.starts_with(&format!("{p}/")));
            if !valid || file.content.len() > MACHINE_TEXT_LIMIT || !paths.insert(path.to_owned()) {
                return Err("invalid_machine_file");
            }
        }
        let total = self.setup_script.len()
            + self.instructions.len()
            + self.skills.iter().map(|s| s.content.len()).sum::<usize>()
            + self.files.iter().map(|f| f.content.len()).sum::<usize>();
        if total > 1024 * 1024 {
            return Err("machine_recipe_too_large");
        }
        if let Some(delivery) = self.delivery(0) {
            let size = serde_json::to_vec(&delivery)
                .map_err(|_| "invalid_machine_recipe")?
                .len();
            if size > MACHINE_DELIVERY_LIMIT {
                return Err("machine_recipe_too_large");
            }
        }
        Ok(())
    }
}

/// A runtime that advertises this applies [`MachineDelivery`] at start. The
/// server only sends `machineDelivery` in the bootstrap to runtimes that
/// advertise it; older runtimes neither receive nor need it.
pub const MACHINE_DELIVERY_CAPABILITY: &str = "rust-machine-delivery-v1";
/// Serialized bound for the delivered part of a recipe. The bootstrap that
/// carries it is persisted by the runtime alongside its identity, so it must
/// stay well below that store's limit even with worst-case JSON escaping.
pub const MACHINE_DELIVERY_LIMIT: usize = 768 * 1024;

/// The part of a machine recipe applied to every task computer at start,
/// without an image: user-level instructions, skills and home files. The
/// setup script is not here; it only runs when the image is built.
///
/// Unknown fields are ignored so a newer server can extend it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineDelivery {
    pub revision: i64,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub skills: Vec<MachineSkill>,
    #[serde(default)]
    pub files: Vec<MachineFile>,
}

impl MachineDelivery {
    /// The same checks the recipe got when it was saved; the runtime repeats
    /// them so it never writes a path the server would have refused.
    pub fn validate(&self) -> Result<(), &'static str> {
        MachineRecipe {
            instructions: self.instructions.clone(),
            skills: self.skills.clone(),
            files: self.files.clone(),
            ..Default::default()
        }
        .validate()
    }
}

impl MachineRecipe {
    /// What a task computer receives at start, or `None` when the recipe
    /// has nothing to apply without an image.
    pub fn delivery(&self, revision: i64) -> Option<MachineDelivery> {
        if self.instructions.trim().is_empty() && self.skills.is_empty() && self.files.is_empty() {
            return None;
        }
        Some(MachineDelivery {
            revision,
            instructions: self.instructions.clone(),
            skills: self.skills.clone(),
            files: self.files.clone(),
        })
    }
}

/// The account's current recipe and the state of its image.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineVersion {
    pub revision: i64,
    pub recipe: MachineRecipe,
    pub created_at: i64,
    /// `none` (uses the shared base), `queued`, `building`, `ready`, `failed`.
    pub image_state: String,
    #[serde(default)]
    pub image_error: Option<String>,
    /// The newest build of the current setup script, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<MachineImageBuild>,
    /// The image new computers start from now, while a newer build is
    /// waiting, running or has failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_good_image: Option<MachineImageBuild>,
    /// Whether the caller may change the shared recipe. In a workspace only
    /// owners, admins and developers may; personal accounts always may.
    #[serde(default = "machine_editable")]
    pub can_edit: bool,
    /// Earlier saves, newest first. Any of them can be restored as a new
    /// version.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub history: Vec<MachineHistoryEntry>,
    /// The caller's own skills and instructions in a workspace. They are
    /// added to the chats this person starts, at start, and are never built
    /// into the image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal: Option<PersonalMachine>,
}

fn machine_editable() -> bool {
    true
}

/// One saved version of the shared machine recipe.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineHistoryEntry {
    pub revision: i64,
    pub created_at: i64,
    /// Saved by the person reading the history.
    #[serde(default)]
    pub by_you: bool,
    /// Set when this version restored an earlier one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_from: Option<i64>,
    /// Short description of what the version holds, e.g.
    /// "Setup script · 2 skills · Instructions".
    #[serde(default)]
    pub summary: String,
}

/// A workspace member's own skills and instructions.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PersonalMachine {
    pub revision: i64,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub skills: Vec<MachineSkill>,
    #[serde(default)]
    pub created_at: i64,
}

impl MachineRecipe {
    /// "Setup script · 2 skills · Instructions · 1 file", or "Empty".
    pub fn summary(&self) -> String {
        let mut parts = vec![];
        if !self.setup_script.trim().is_empty() {
            parts.push("Setup script".to_owned());
        }
        match self.skills.len() {
            0 => {}
            1 => parts.push("1 skill".into()),
            n => parts.push(format!("{n} skills")),
        }
        if !self.instructions.trim().is_empty() {
            parts.push("Instructions".into());
        }
        match self.files.len() {
            0 => {}
            1 => parts.push("1 file".into()),
            n => parts.push(format!("{n} files")),
        }
        if parts.is_empty() {
            "Empty".into()
        } else {
            parts.join(" · ")
        }
    }
    /// A member's personal part: instructions and skills only. Setup
    /// scripts and home files belong to the shared recipe.
    pub fn validate_personal(&self) -> Result<(), &'static str> {
        if !self.setup_script.trim().is_empty() || !self.files.is_empty() {
            return Err("personal_machine_recipe_invalid");
        }
        self.validate()
    }
}

/// Personal settings win over the workspace's: a personal skill replaces a
/// workspace skill with the same name, and personal instructions follow the
/// workspace's under a heading that says they take precedence. The
/// repository's own `AGENTS.md` stays above both because it lives in the
/// checkout, and built-in agent defaults stay below.
pub fn merge_personal_delivery(
    workspace: Option<MachineDelivery>,
    personal: &PersonalMachine,
) -> Option<MachineDelivery> {
    if personal.instructions.trim().is_empty() && personal.skills.is_empty() {
        return workspace;
    }
    let mut merged = workspace.unwrap_or(MachineDelivery {
        revision: 0,
        instructions: String::new(),
        skills: vec![],
        files: vec![],
    });
    let personal_instructions = personal.instructions.trim();
    if !personal_instructions.is_empty() {
        merged.instructions = if merged.instructions.trim().is_empty() {
            personal_instructions.to_owned()
        } else {
            format!(
                "{}\n\n# Personal instructions\n\nThese come from the person who started this chat. Where they differ from the workspace instructions above, follow these.\n\n{personal_instructions}\n",
                merged.instructions.trim_end()
            )
        };
    }
    for skill in &personal.skills {
        merged.skills.retain(|s| s.name != skill.name);
        merged.skills.push(skill.clone());
    }
    Some(merged)
}

/// Which settings a machine save changes.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MachineScope {
    /// The shared recipe: the account's, or the workspace's.
    #[default]
    Workspace,
    /// The caller's own skills and instructions in a workspace.
    Personal,
}
impl MachineScope {
    fn is_workspace(&self) -> bool {
        *self == Self::Workspace
    }
}

mod image;
pub use image::{MachineImageBuild, MachineImageRepository};
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveMachine {
    pub expected_revision: i64,
    pub recipe: MachineRecipe,
    #[serde(default, skip_serializing_if = "MachineScope::is_workspace")]
    pub scope: MachineScope,
    /// Restore this earlier shared revision as a new revision. `recipe` is
    /// ignored; the stored recipe of that revision is saved again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_revision: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StagingCandidate {
    pub provider_id: ProviderId,
    pub release_id: String,
    pub status: String,
    pub expires_at: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staging_candidate: Option<StagingCandidate>,
    pub providers: Vec<ProviderCapabilities>,
    pub can_configure: bool,
    pub can_allocate: bool,
    pub allocation_blockers: Vec<String>,
    /// Internal id of the provider the server runs new cloud computers on.
    /// Clients send it back when creating; it is never shown to people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_provider: Option<ProviderId>,
    /// Sizes for new cloud computers, with the account's plan limits.
    #[serde(default)]
    pub computer_sizes: Vec<crate::cloud_billing::plans::SizeOption>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recipe_supports_setup_and_services_but_not_plaintext_credential_fields() {
        let mut recipe: EnvironmentRecipe = serde_json::from_value(serde_json::json!({"scripts":{"initialize":"sudo apt-get install -y jq\nnpm ci"},"startup":[{"name":"web","command":"npm run dev","port":3000}],"environment":{"NODE_ENV":"development"},"secretBindings":["secret_registry"]})).unwrap();
        assert_eq!(recipe.validate(), Ok(()));
        recipe
            .environment
            .insert("NPM_TOKEN".into(), "must-not-be-in-a-recipe".into());
        assert_eq!(
            recipe.validate(),
            Err("environment_secret_binding_required")
        );
    }
}

#[cfg(test)]
mod machine_recipe_tests {
    use super::*;
    #[test]
    fn personal_skills_and_instructions_win_over_the_workspace() {
        let skill = |name: &str, content: &str| MachineSkill {
            name: name.into(),
            content: content.into(),
        };
        let workspace = MachineDelivery {
            revision: 3,
            instructions: "Use pnpm.".into(),
            skills: vec![skill("review", "workspace"), skill("deploy", "workspace")],
            files: vec![MachineFile {
                path: ".gitconfig".into(),
                content: "[user]".into(),
            }],
        };
        let personal = PersonalMachine {
            revision: 1,
            instructions: "Answer briefly.".into(),
            skills: vec![skill("review", "mine")],
            created_at: 0,
        };
        let merged = merge_personal_delivery(Some(workspace.clone()), &personal).unwrap();
        assert_eq!(merged.revision, 3);
        assert!(merged.instructions.starts_with("Use pnpm."));
        assert!(merged.instructions.contains("# Personal instructions"));
        assert!(merged.instructions.trim_end().ends_with("Answer briefly."));
        assert_eq!(merged.skills.len(), 2);
        assert_eq!(
            merged
                .skills
                .iter()
                .find(|s| s.name == "review")
                .unwrap()
                .content,
            "mine"
        );
        assert_eq!(merged.files, workspace.files);
        // Nothing personal leaves the workspace delivery untouched.
        assert_eq!(
            merge_personal_delivery(Some(workspace.clone()), &PersonalMachine::default()),
            Some(workspace)
        );
        // Personal settings alone are still delivered.
        let alone = merge_personal_delivery(None, &personal).unwrap();
        assert_eq!(alone.instructions, "Answer briefly.");
        assert_eq!(alone.validate(), Ok(()));
    }
    #[test]
    fn personal_recipes_hold_only_skills_and_instructions() {
        let mut recipe = MachineRecipe {
            instructions: "Mine".into(),
            ..Default::default()
        };
        assert_eq!(recipe.validate_personal(), Ok(()));
        recipe.setup_script = "apt-get install jq".into();
        assert_eq!(
            recipe.validate_personal(),
            Err("personal_machine_recipe_invalid")
        );
        assert_eq!(recipe.summary(), "Setup script · Instructions");
        assert_eq!(MachineRecipe::default().summary(), "Empty");
    }
    #[test]
    fn older_save_requests_still_parse() {
        let save: SaveMachine =
            serde_json::from_value(serde_json::json!({"expectedRevision":1,"recipe":{}})).unwrap();
        assert_eq!(save.scope, MachineScope::Workspace);
        assert_eq!(save.restore_revision, None);
        assert_eq!(
            serde_json::to_value(&save).unwrap(),
            serde_json::json!({"expectedRevision":1,"recipe":MachineRecipe::default()})
        );
    }

    #[test]
    fn machine_recipe_rejects_credential_paths_and_bad_names() {
        let mut recipe = MachineRecipe {
            setup_script: "sudo apt-get install -y ffmpeg".into(),
            skills: vec![MachineSkill {
                name: "release-notes".into(),
                content: "# Release notes".into(),
            }],
            files: vec![MachineFile {
                path: ".gitconfig".into(),
                content: "[user]\n".into(),
            }],
            ..Default::default()
        };
        assert_eq!(recipe.validate(), Ok(()));
        assert!(!recipe.is_empty());
        for path in [
            ".ssh/config",
            ".claude/.credentials.json",
            "../etc/passwd",
            "/root/x",
            "a//b",
            ".codex/auth.json",
            ".gemini/antigravity-cli",
            ".gemini/antigravity-cli/antigravity-oauth-token",
            crate::cloud_auth::antigravity::TOKEN_FILE_IN_HOME,
        ] {
            recipe.files = vec![MachineFile {
                path: path.into(),
                content: String::new(),
            }];
            assert_eq!(recipe.validate(), Err("invalid_machine_file"), "{path}");
        }
        recipe.files = vec![];
        recipe.skills = vec![MachineSkill {
            name: "Bad Name".into(),
            content: String::new(),
        }];
        assert_eq!(recipe.validate(), Err("invalid_machine_skill"));
        assert!(MachineRecipe::default().is_empty());
    }
}

/// The guest requests a fresh fork credential for each workspace command.
pub const WORKSPACE_FORK_SENDER_CAPABILITY: &str = "workspace-fork-sender-v1";
