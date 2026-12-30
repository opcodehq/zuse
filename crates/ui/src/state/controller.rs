//! The computer that owns the account for cloud work, as it is connected now.
//!
//! A workspace switch replaces a state's engine connection, and the engine
//! refuses requests stamped with the workspace that was open before. What
//! outlives a switch (a cloud computer's connection, a cloud chat, an
//! account route) therefore holds this handle, never an [`EngineHandle`]:
//! its state swaps the engine in one place ([`AppState::set_engine`]) and
//! every holder's next call goes out on the current connection.
use super::*;
use tokio::sync::watch;

#[derive(Clone)]
pub struct Controller(Arc<watch::Sender<EngineHandle>>);

impl Controller {
    fn new(engine: EngineHandle) -> Self {
        Self(Arc::new(watch::Sender::new(engine)))
    }

    /// The current engine. For one operation; keep the controller instead.
    pub(crate) fn engine(&self) -> EngineHandle {
        self.0.borrow().clone()
    }

    /// The current engine's client. For one operation, like [`Self::engine`].
    pub(crate) fn client(&self) -> ControllerClient {
        ControllerClient(self.engine())
    }

    /// Changes whenever the engine is replaced.
    pub(crate) fn changes(&self) -> watch::Receiver<EngineHandle> {
        self.0.subscribe()
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// A controller no state swaps, for tests and fixtures.
    #[cfg(any(test, feature = "appshots-fixture", feature = "image-links-fixture"))]
    pub(crate) fn from_test_client(client: RpcClient) -> Self {
        Self::new(EngineHandle::from_test_client(client))
    }
}

#[cfg(any(test, feature = "image-links-fixture"))]
impl From<EngineHandle> for Controller {
    fn from(engine: EngineHandle) -> Self {
        Self::new(engine)
    }
}

/// Keeps the engine alive for the call it is used for.
pub(crate) struct ControllerClient(EngineHandle);

impl std::ops::Deref for ControllerClient {
    type Target = RpcClient;
    fn deref(&self) -> &RpcClient {
        self.0.client()
    }
}

impl AppState {
    /// The only place a state's engine is installed: everything holding its
    /// controller moves to `engine` with it.
    pub(super) fn set_engine(&mut self, engine: EngineHandle) {
        match &self.controller {
            Some(controller) => {
                controller.0.send_replace(engine.clone());
            }
            None => self.controller = Some(Controller::new(engine.clone())),
        }
        self.engine = Some(engine);
    }

    /// This state's engine as a controller, while it has one.
    pub(crate) fn controller(&self) -> Option<Controller> {
        self.engine.as_ref()?;
        self.controller.clone()
    }

    /// This state's controller, also while a workspace switch replaces its
    /// engine. What is opened with it meanwhile first waits for the next
    /// engine ([`crate::computers::switch_settled`]).
    pub(crate) fn controller_through_switch(&self) -> Option<Controller> {
        self.controller
            .clone()
            .filter(|_| self.engine.is_some() || self.replacing_foreground())
    }

    /// This state's controller, connected right now or not. To recognize what
    /// it opened, not to call with.
    pub(crate) fn own_controller(&self) -> Option<&Controller> {
        self.controller.as_ref()
    }

    /// Whether `controller` is this state's, connected right now or not.
    pub(crate) fn is_controller(&self, controller: &Controller) -> bool {
        self.controller
            .as_ref()
            .is_some_and(|own| own.same(controller))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    /// The types that may keep an engine or its client in a field. Everything
    /// else keeps a [`super::Controller`], or asks its state at call time: a
    /// kept engine is refused for good once its workspace is switched away.
    const HOLDERS: &[(&str, &str)] = &[
        // The engine itself, and the one place that swaps it.
        ("state.rs", "AppState"),
        ("state.rs", "InProcessEngine"),
        ("state.rs", "RemoteEngine"),
        ("state/remote_connection.rs", "RemoteEngine"),
        ("state/controller.rs", "Controller"),
        ("state/controller.rs", "ControllerClient"),
        ("state/cloud_connection.rs", "Watch"),
        // Its own socket for forwarded ports, dialed again through the
        // controller once it closes.
        ("port_forward.rs", "Link"),
        // Published again from the state whenever its engine changes.
        ("computers.rs", "ThisComputerEngine"),
        // Views that compare theirs with the state's and take the new one.
        ("composer/tray.rs", "UsageRecovery"),
        ("desktop_import.rs", "Onboarding"),
        ("files/git_status.rs", "GitStatusSource"),
        ("files/mod.rs", "FilesSurface"),
        ("git_controls.rs", "GitPanel"),
        ("mcp_app/mod.rs", "McpApp"),
        ("pr_watch.rs", "PrWatchControl"),
        ("pull_request_flows.rs", "MergeQueue"),
        ("pull_request_flows.rs", "PullRequestFlowControl"),
        ("pull_request_link.rs", "PullRequestLinkControl"),
        ("pull_request_review.rs", "ReviewDesk"),
        ("recovery.rs", "RecoveryCard"),
        ("settings/analytics.rs", "AnalyticsCard"),
        ("settings/managed_access.rs", "ManagedAccessCard"),
        ("settings/pairing.rs", "PairingCard"),
        ("settings/usage_resume.rs", "UsageResumeCard"),
        ("shell/search_warm.rs", "SearchWarm"),
        ("shell/sidebar_pins.rs", "PendingSidebarPins"),
        ("state/pull_request_route.rs", "PullRequestRoute"),
        ("visuals.rs", "VisualFrame"),
        ("voice.rs", "VoiceController"),
        // One operation, or one open panel of the workspace on screen.
        ("dictation.rs", "Native"),
        ("files/client.rs", "EngineFilesTransport"),
        ("shell/agent_usage.rs", "AgentUsage"),
        // Hands the next engine to calls made during a switch; keeps none.
        ("state/foreground.rs", "Foreground"),
        ("shell/cloud_conversation/monitor.rs", "Transport"),
        ("shell/computer_rows.rs", "ComputerRows"),
        ("simulator.rs", "SimulatorPane"),
        ("submit.rs", "Route"),
        ("tool_images.rs", "Loader"),
    ];

    fn sources(folder: &Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|kind| kind == "rs") {
                found.push(path);
            }
        }
    }

    /// The types in `source` with a field of an engine's type. Reads rustfmt's
    /// layout: a type's body ends at the first brace as deep as its start.
    fn holders(source: &str) -> Vec<String> {
        let keeps = |line: &str| {
            !line.trim_start().starts_with("//")
                && line
                    .split(|c: char| !c.is_alphanumeric() && c != '_')
                    .any(|word| matches!(word, "EngineHandle" | "RpcClient"))
        };
        let mut found = Vec::new();
        let mut body: Option<(usize, String)> = None;
        for line in source.lines() {
            let depth = line.len() - line.trim_start().len();
            if let Some((start, name)) = &body {
                if depth == *start && line.trim_start().starts_with(['}', ')']) {
                    body = None;
                } else if keeps(line) && found.last() != Some(name) {
                    found.push(name.clone());
                }
                continue;
            }
            let words: Vec<&str> = line.split_whitespace().collect();
            let Some(at) = words
                .iter()
                .position(|word| matches!(*word, "struct" | "enum"))
                .filter(|at| *at == 0 || words[0].starts_with("pub"))
            else {
                continue;
            };
            let Some(name) = words.get(at + 1) else {
                continue;
            };
            let name: String = name
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if line.trim_end().ends_with(['{', '(']) {
                body = Some((depth, name));
            } else if keeps(line) {
                found.push(name);
            }
        }
        found
    }

    #[test]
    fn nothing_new_keeps_an_engine_past_a_workspace_switch() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        let mut unexpected = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for path in files {
            let file = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if file.ends_with("tests.rs") || file.ends_with("test_support.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            // Only what ships: a file's tests come last.
            let tests = source
                .match_indices("\n#[cfg(test)]\nmod ")
                .find(|(at, start)| {
                    let rest = &source[at + start.len()..];
                    rest.lines().next().is_some_and(|line| line.ends_with('{'))
                });
            let shipped = &source[..tests.map_or(source.len(), |(at, _)| at)];
            for name in holders(shipped) {
                match HOLDERS
                    .iter()
                    .find(|(at, holder)| *at == file && *holder == name)
                {
                    Some(known) => {
                        seen.insert(known);
                    }
                    None => unexpected.push(format!("{file}: {name}")),
                }
            }
        }
        assert!(
            unexpected.is_empty(),
            "keep a `state::Controller` instead of an engine: {unexpected:?}"
        );
        let gone: Vec<_> = HOLDERS
            .iter()
            .filter(|holder| !seen.contains(holder))
            .collect();
        assert!(gone.is_empty(), "no longer keep an engine: {gone:?}");
        // The shape the bug had.
        assert_eq!(
            holders("pub struct CloudTarget {\n    pub controller: EngineHandle,\n}"),
            ["CloudTarget"]
        );
    }
}
