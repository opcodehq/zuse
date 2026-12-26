//! The engine in a WSL distribution, as one of a computer's routes. There is
//! nothing to pair and no address: this app starts the engine itself.
use super::remote_connection::Source;
use super::*;
use tokio_util::sync::CancellationToken;

/// Names this run of the app, so an engine started again after a dropped
/// connection continues with it (see [`zuse_wsl::connect`]).
fn session() -> &'static str {
    static SESSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SESSION.get_or_init(|| uuid::Uuid::new_v4().to_string())
}

struct Wsl {
    distro: String,
    closed: CancellationToken,
}

/// The connection source of the distribution's engine.
pub(super) fn route(distro: String) -> Arc<dyn Source> {
    Arc::new(Wsl {
        distro,
        closed: CancellationToken::new(),
    })
}

fn rpc_error(error: zuse_wsl::Error) -> RpcError {
    match error {
        zuse_wsl::Error::Unreachable(message) => RpcError::Transport(message),
        zuse_wsl::Error::Unsupported(message) => RpcError::Failed(message),
    }
}

#[async_trait]
impl Source for Wsl {
    fn cancellation(&self) -> CancellationToken {
        self.closed.clone()
    }
    fn closed_message(&self) -> &'static str {
        "WSL was turned off for this app. Turn it on again in Settings."
    }
    fn connect_limit(&self) -> Option<std::time::Duration> {
        // Starting Linux and, the first time or after an update, installing.
        Some(std::time::Duration::from_secs(450))
    }
    async fn connect(self: Arc<Self>) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
        // Asked every time: starting wsl.exe without WSL offers to install it.
        if !zuse_wsl::installed() {
            return Err(RpcError::Failed(
                "Windows Subsystem for Linux isn't installed on this computer.".into(),
            ));
        }
        let bundle = zuse_wsl::Bundle::find().map_err(rpc_error)?;
        let launcher = zuse_wsl::Launcher::default();
        let channel = zuse_wsl::connect(&launcher, &self.distro, &bundle, session())
            .await
            .map_err(rpc_error)?;
        Ok((channel, RouteTarget::Wsl(self.distro.clone()).key()))
    }
}

/// How often the distribution is tried at launch before Windows is used.
const START_ATTEMPTS: usize = 3;
const RETRY_AFTER: std::time::Duration =
    std::time::Duration::from_millis(if cfg!(test) { 10 } else { 2000 });
/// All of those attempts together.
const START_LIMIT: std::time::Duration = std::time::Duration::from_secs(180);
/// How long the engine gets to stop when the app quits.
const STOP_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Where this computer's engine runs, once it is known for this launch.
#[derive(Clone, Default)]
enum Place {
    #[default]
    Starting,
    Wsl,
    /// WSL couldn't be used. `refused`: nor will it the next time.
    Windows {
        reason: String,
        refused: bool,
    },
}

/// This computer's own engine run in a WSL distribution, with none on
/// Windows ("WSL only"). The first connection of a launch decides: when the
/// distribution can't be used, this launch runs on Windows. After that it
/// never changes, so a dropped connection is only ever a dropped connection.
pub struct WslOnly {
    distro: String,
    ipc_port: u16,
    launcher: zuse_wsl::Launcher,
    /// `None`: the one packaged with this app.
    bundle: Option<zuse_wsl::Bundle>,
    place: std::sync::Mutex<Place>,
    deciding: tokio::sync::Mutex<()>,
    /// Keeps the engine running. Connections come and go beside it (another
    /// workspace, a sign-out, voice) and must not take its agents with them.
    held: tokio::sync::Mutex<Option<zuse_rpc::reconnect::Channel>>,
    forwarding: std::sync::Once,
    stopping: CancellationToken,
}

impl WslOnly {
    pub fn new(distro: String, ipc_port: u16) -> Arc<Self> {
        Self::with(distro, ipc_port, zuse_wsl::Launcher::default(), None)
    }

    fn with(
        distro: String,
        ipc_port: u16,
        launcher: zuse_wsl::Launcher,
        bundle: Option<zuse_wsl::Bundle>,
    ) -> Arc<Self> {
        Arc::new(Self {
            distro,
            ipc_port,
            launcher,
            bundle,
            place: Default::default(),
            deciding: Default::default(),
            held: Default::default(),
            forwarding: std::sync::Once::new(),
            stopping: CancellationToken::new(),
        })
    }

    pub(crate) fn distro(&self) -> &str {
        &self.distro
    }

    fn place(&self) -> Place {
        self.place.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn settle(&self, place: Place) {
        *self.place.lock().unwrap_or_else(|e| e.into_inner()) = place;
    }

    /// Why this launch runs on Windows after all, and whether the next one
    /// would as well.
    pub(crate) fn fell_back(&self) -> Option<(String, bool)> {
        match self.place() {
            Place::Windows { reason, refused } => Some((reason, refused)),
            Place::Starting | Place::Wsl => None,
        }
    }

    /// Open this computer's engine. `None`: it runs on Windows.
    pub(super) async fn bootstrap(self: &Arc<Self>) -> anyhow::Result<Option<EngineHandle>> {
        let _deciding = self.deciding.lock().await;
        match self.place() {
            Place::Windows { .. } => return Ok(None),
            Place::Wsl => {
                self.hold().await.map_err(rpc_error)?;
                return self.attach().await.map(Some);
            }
            Place::Starting => {}
        }
        let mut problem = None;
        let attempts = async {
            for attempt in 0..START_ATTEMPTS {
                if attempt > 0 {
                    tokio::time::sleep(RETRY_AFTER).await;
                }
                let (reason, refused) = match self.hold().await {
                    Ok(()) => match self.attach().await {
                        Ok(handle) => return Some(handle),
                        Err(error) => (error.to_string(), false),
                    },
                    Err(error) => (
                        error.to_string(),
                        matches!(error, zuse_wsl::Error::Unsupported(_)),
                    ),
                };
                tracing::warn!(attempt, refused, %reason, "WSL didn't start");
                problem = Some((reason, refused));
                if refused {
                    break;
                }
            }
            None
        };
        if let Ok(Some(handle)) = tokio::time::timeout(START_LIMIT, attempts).await {
            self.settle(Place::Wsl);
            self.forward_local_clients();
            return Ok(Some(handle));
        }
        // Nothing of it may keep running beside the engine on Windows.
        self.release().await;
        let (reason, refused) = problem.unwrap_or_else(|| {
            (
                format!("{} took too long to start Zuse.", self.distro),
                false,
            )
        });
        self.settle(Place::Windows { reason, refused });
        Ok(None)
    }

    async fn attach(self: &Arc<Self>) -> anyhow::Result<EngineHandle> {
        let source = Arc::new(ThisComputer {
            engine: self.clone(),
            closed: CancellationToken::new(),
        });
        super::remote_connection::bootstrap(source, None).await
    }

    /// Have the engine running, starting it (again) when it isn't.
    async fn hold(&self) -> Result<(), zuse_wsl::Error> {
        let mut held = self.held.lock().await;
        if held
            .as_ref()
            .is_some_and(|engine| !engine.closed.is_cancelled())
        {
            return Ok(());
        }
        *held = None;
        let bundle = self.bundle()?;
        let engine = zuse_wsl::hold(&self.launcher, &self.distro, &bundle, session());
        *held = Some(tokio::select! {
            biased;
            _ = self.stopping.cancelled() => {
                return Err(zuse_wsl::Error::Unreachable("Zuse is closing.".into()));
            }
            engine = engine => engine?,
        });
        Ok(())
    }

    fn bundle(&self) -> Result<zuse_wsl::Bundle, zuse_wsl::Error> {
        match &self.bundle {
            Some(bundle) => Ok(bundle.clone()),
            None => zuse_wsl::Bundle::find(),
        }
    }

    /// One more connection to the engine.
    async fn open(&self) -> Result<zuse_rpc::reconnect::Channel, zuse_wsl::Error> {
        self.hold().await?;
        let bundle = self.bundle()?;
        zuse_wsl::connect(&self.launcher, &self.distro, &bundle, session()).await
    }

    /// Stop the engine and wait until its agents and files are settled.
    async fn release(&self) {
        let Some(engine) = self.held.lock().await.take() else {
            return;
        };
        let closed = engine.closed.clone();
        drop(engine);
        if tokio::time::timeout(STOP_LIMIT, closed.cancelled())
            .await
            .is_err()
        {
            tracing::warn!("the engine in WSL is still stopping");
        }
    }

    /// Answer on the port an engine on Windows would have, so the `zuse`
    /// command and the app's own helpers reach this computer's engine there
    /// as always. Local clients only, under the same rules.
    fn forward_local_clients(self: &Arc<Self>) {
        if self.ipc_port == 0 {
            return;
        }
        let engine = self.clone();
        self.forwarding.call_once(move || {
            tokio::spawn(async move {
                let stopping = engine.stopping.clone();
                tokio::select! {
                    _ = stopping.cancelled() => {}
                    _ = forward(engine) => {}
                }
            });
        });
    }
}

async fn forward(engine: Arc<WslOnly>) {
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", engine.ipc_port)).await {
        Ok(listener) => listener,
        Err(error) => {
            tracing::warn!(port = engine.ipc_port, %error, "`zuse` commands can't reach WSL");
            return;
        }
    };
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            continue;
        };
        let engine = engine.clone();
        tokio::spawn(async move {
            let Some((replies, mut requests)) = zuse_rpc::accept_ws_frames(stream).await else {
                return;
            };
            let mut channel = match engine.open().await {
                Ok(channel) => channel,
                Err(error) => {
                    tracing::warn!(%error, "a local client couldn't reach WSL");
                    return;
                }
            };
            loop {
                let sent = tokio::select! {
                    request = requests.recv() => match request {
                        Some(request) => channel.outgoing.send(request).await.is_ok(),
                        None => false,
                    },
                    reply = channel.incoming.recv() => match reply {
                        Some(reply) => replies.send(reply).await.is_ok(),
                        None => false,
                    },
                };
                if !sent {
                    return;
                }
            }
        });
    }
}

struct ThisComputer {
    engine: Arc<WslOnly>,
    closed: CancellationToken,
}

#[async_trait]
impl Source for ThisComputer {
    fn cancellation(&self) -> CancellationToken {
        self.closed.clone()
    }
    fn closed_message(&self) -> &'static str {
        "Zuse in WSL has to be opened again."
    }
    fn connect_limit(&self) -> Option<std::time::Duration> {
        Some(std::time::Duration::from_secs(450))
    }
    fn wsl_only(&self) -> Option<&str> {
        Some(&self.engine.distro)
    }
    async fn connect(self: Arc<Self>) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
        let channel = self.engine.open().await.map_err(rpc_error)?;
        Ok((channel, RouteTarget::Wsl(self.engine.distro.clone()).key()))
    }
    async fn shut_down(&self) {
        self.engine.stopping.cancel();
        self.engine.release().await;
    }
}

impl EngineBootConfig {
    /// The distribution this computer's engine was to run in, whether or not
    /// it does ([`WslOnly::fell_back`]).
    pub(crate) fn wsl_only(&self) -> Option<&Arc<WslOnly>> {
        match &self.target {
            Some(RemoteTarget::WslOnly(engine)) => Some(engine),
            _ => None,
        }
    }

    /// The distribution this computer's engine runs in.
    pub(crate) fn wsl_only_distro(&self) -> Option<&str> {
        self.wsl_only()
            .filter(|engine| engine.fell_back().is_none())
            .map(|engine| engine.distro())
    }

    /// Where the views keep what names this computer's projects and devices.
    /// An engine in WSL has its own, so Windows' come back as they were.
    pub(super) fn view_dir(&self) -> std::path::PathBuf {
        match self.wsl_only_distro() {
            Some(distro) => self.data_dir.join("wsl-only").join(distro),
            None => self.data_dir.clone(),
        }
    }

    /// Whether this window's engine reads the disk of the system the app
    /// runs on, so the system's own folder picker names its folders.
    pub(crate) fn shares_this_disk(&self) -> bool {
        self.target.is_none() || (self.wsl_only().is_some() && self.wsl_only_distro().is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;

    #[test]
    fn a_distribution_has_minutes_to_start_and_only_a_refusal_waits_for_the_user() {
        let mut config = super::super::tests::boot_config(None);
        config.target = Some(RemoteTarget::Routes(ComputerRoutes::single(
            RouteTarget::Wsl("Ubuntu".into()),
        )));
        let target = BootTarget::of(&config);
        assert_eq!(target, BootTarget::Wsl);
        assert!(target.another_computer());
        assert!(target.deadline() > route("Ubuntu".into()).connect_limit());
        let error = |error| anyhow::Error::new(rpc_error(error));
        assert!(boot_unreachable(
            target,
            &error(zuse_wsl::Error::Unreachable("starting".into()))
        ));
        assert!(!boot_unreachable(
            target,
            &error(zuse_wsl::Error::Unsupported("too old".into()))
        ));
    }

    /// Stands in for `wsl.exe` and the engine at once: it counts how often
    /// the engine is held, and answers every request with its identity.
    #[cfg(target_os = "linux")]
    struct Fake {
        root: tempfile::TempDir,
    }

    #[cfg(target_os = "linux")]
    impl Fake {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            std::fs::write(root.path().join("binding"), "one").unwrap();
            let script = format!(
                r#"#!/bin/sh
root='{root}'
if [ -e "$root/broken" ]; then echo try >> "$root/tries"; echo 'no network yet' >&2; exit 1; fi
if [ "$2" != Ubuntu ]; then echo 'WSL_E_DISTRO_NOT_FOUND'; exit 1; fi
echo '{ready}'
case "$*" in
  *--hold*)
    echo held >> "$root/held"
    while read -r _; do :; done
    echo stopped >> "$root/held"
    exit 0;;
esac
while read -r line; do
  [ "$line" = "" ] && continue
  id=$(printf %s "$line" | sed 's/.*"id":\([0-9]*\).*/\1/')
  printf '{{"id":%s,"ok":{{"deviceId":"linux","workspaceScope":"local","capabilities":["workspace-runtime-binding:%s"]}}}}\n' "$id" "$(cat "$root/binding")"
done
"#,
                root = root.path().display(),
                ready = zuse_wsl::HOST_READY,
            );
            use std::os::unix::fs::PermissionsExt;
            let wsl = root.path().join("wsl");
            std::fs::write(&wsl, script).unwrap();
            std::fs::set_permissions(&wsl, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(root.path().join("engine.sha256"), "a".repeat(64)).unwrap();
            Self { root }
        }

        fn engine(&self, distro: &str, port: u16) -> Arc<WslOnly> {
            let bundle = zuse_wsl::Bundle::at(&self.root.path().join("engine")).unwrap();
            let launcher = zuse_wsl::Launcher::at(self.root.path().join("wsl"));
            WslOnly::with(distro.into(), port, launcher, Some(bundle))
        }

        fn lines(&self, file: &str) -> Vec<String> {
            let text = std::fs::read_to_string(self.root.path().join(file)).unwrap_or_default();
            text.lines().map(str::to_owned).collect()
        }
    }

    fn config(engine: &Arc<WslOnly>) -> EngineBootConfig {
        super::super::tests::boot_config(Some(RemoteTarget::WslOnly(engine.clone())))
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn wsl_only_keeps_one_engine_for_every_connection_and_stops_it_on_quit() {
        let fake = Fake::new();
        let port = {
            let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            free.local_addr().unwrap().port()
        };
        let engine = fake.engine("Ubuntu", port);
        let config = config(&engine);
        assert_eq!(BootTarget::of(&config), BootTarget::ThisComputer);
        assert!(!config.shares_this_disk());

        let first = EngineHandle::bootstrap(config.clone()).await.unwrap();
        assert_eq!(first.wsl_only(), Some("Ubuntu"));
        assert_eq!(first.engine_info().device_id, "linux");
        // Another workspace replaces the connection; the engine stays.
        let second = EngineHandle::bootstrap(config.clone()).await.unwrap();
        drop(first);
        // Local clients find it where an engine on Windows would be.
        let url = format!("ws://127.0.0.1:{port}");
        let mut client = zuse_rpc::connect_ws(&url).await;
        for _ in 0..50 {
            if client.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            client = zuse_rpc::connect_ws(&url).await;
        }
        let info = client
            .unwrap()
            .call_unstamped(methods::ENGINE_INFO, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(info["deviceId"], "linux");
        assert_eq!(fake.lines("held"), ["held"]);

        second.shutdown().await;
        assert_eq!(fake.lines("held"), ["held", "stopped"]);
        assert!(EngineHandle::bootstrap(config).await.is_err());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread")]
    async fn windows_is_used_when_wsl_cannot_be_and_only_a_refusal_lasts() {
        let fake = Fake::new();
        let gone = fake.engine("Gone", 0);
        assert!(gone.bootstrap().await.unwrap().is_none());
        let (reason, refused) = gone.fell_back().unwrap();
        assert!(refused && reason.contains("Gone"), "{reason}");

        std::fs::write(fake.root.path().join("broken"), "").unwrap();
        let starting = fake.engine("Ubuntu", 0);
        assert!(starting.bootstrap().await.unwrap().is_none());
        let (reason, refused) = starting.fell_back().unwrap();
        assert!(!refused && reason.contains("no network yet"), "{reason}");
        assert_eq!(fake.lines("tries").len(), START_ATTEMPTS);
        // This launch stays on Windows, with Windows' folders and views.
        std::fs::remove_file(fake.root.path().join("broken")).unwrap();
        assert!(starting.bootstrap().await.unwrap().is_none());
        let config = config(&starting);
        assert!(config.shares_this_disk());
        assert_eq!(config.wsl_only_distro(), None);
        assert_eq!(config.view_dir(), config.data_dir);
    }

    /// Signing out changes what the engine answers as. This computer follows
    /// it; it never asks to be opened again like another computer.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn an_account_change_in_wsl_reopens_this_computer(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        cx.update(|cx| gpui_tokio::init_from_handle(cx, runtime.handle().clone()));
        let fake = Fake::new();
        let engine = fake.engine("Ubuntu", 0);
        let state = cx.new(|_| AppState::new());
        cx.update(|cx| AppState::bootstrap(state.clone(), config(&engine), cx));
        let wait = |cx: &mut gpui::TestAppContext, done: &dyn Fn(&AppState) -> bool| {
            for _ in 0..500 {
                cx.run_until_parked();
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(50));
                if state.read_with(cx, |state, _| done(state)) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("it never happened");
        };
        wait(cx, &|state| state.connection == ConnectionStatus::Ready);
        state.read_with(cx, |state, _| {
            assert!(state.is_remote_host() && !state.opens_another_computer());
        });
        std::fs::write(fake.root.path().join("binding"), "two").unwrap();
        // The engine goes, and its connections with it.
        runtime.block_on(async {
            engine.held.lock().await.take();
        });
        state.update(cx, |state, _| state.workspace_switch_requested = false);
        let pid = std::process::id().to_string();
        let killed = std::process::Command::new("pkill")
            .args(["-P", &pid, "-f"])
            .arg(fake.root.path().join("wsl"))
            .status()
            .unwrap();
        assert!(killed.success());
        wait(cx, &|state| state.workspace_switch_requested);
    }
}
