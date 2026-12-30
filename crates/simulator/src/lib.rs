//! Host simulator controller. No tools are installed and no devices boot on discovery.
mod agents;
pub mod phones;
mod process;
mod setup;
mod simcloud;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
pub use process::{Runner, SystemRunner, Toolchain};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use zuse_protocol::simulators::{Device, Frame, Input, Platform, Requirement, State, Target};

const MAX_PNG_BYTES: usize = 5 * 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const BOOT_TIMEOUT: Duration = Duration::from_secs(120);
const CLOUD_CATALOG_TTL: Duration = Duration::from_secs(600);
type SessionKey = (String, String);
/// Cloud phones are billed while running, so each belongs to exactly one chat session.
#[derive(Default)]
struct Cloud {
    devices: Vec<Device>,
    /// Why a catalog could not be read. People see these, so they name no provider.
    errors: Vec<String>,
    fetched: Option<Instant>,
    starting: HashSet<SessionKey>,
    phones: HashMap<SessionKey, phones::Phone>,
}
/// A cloud start in flight for one chat session; released however the start ends.
struct Reservation(Simulators, SessionKey);
impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.cloud().starting.remove(&self.1);
    }
}
#[derive(Default)]
struct Chat {
    /// Changes whenever the chat's sessions are dropped, so a cloud start admitted
    /// before that can tell it must not publish its phone.
    generation: u64,
    enabled: bool,
    agent_access: bool,
    sessions: HashMap<String, Device>,
}
struct Inner {
    stop: tokio::sync::watch::Sender<bool>,
    runner: Arc<dyn Runner>,
    tools: Toolchain,
    setup: Option<setup::DeviceSetup>,
    agents: Option<agents::Agents>,
    catalog: std::sync::Mutex<(Vec<Requirement>, Vec<Device>)>,
    /// Providers the execution host has its own key for; they bill that account directly.
    own_phones: Vec<Arc<dyn phones::PhoneHost>>,
    /// Zuse cloud phones for the signed-in account, used when there is no own key for
    /// their provider.
    cloud_phones: std::sync::RwLock<Option<Arc<dyn phones::PhoneHost>>>,
    /// Lock order: `chats` before `cloud`.
    cloud: std::sync::Mutex<Cloud>,
    chats: std::sync::Mutex<HashMap<String, Chat>>,
    generations: std::sync::atomic::AtomicU64,
    /// Serializes lifecycle and input against shutdown; each capture is bounded.
    operation: Mutex<()>,
}
#[derive(Clone)]
pub struct Simulators(Arc<Inner>);
impl Default for Simulators {
    fn default() -> Self {
        Self::new(Arc::new(SystemRunner), Toolchain::default())
    }
}
impl Simulators {
    pub fn new(runner: Arc<dyn Runner>, tools: Toolchain) -> Self {
        Self(Arc::new(Inner {
            stop: tokio::sync::watch::channel(false).0,
            runner,
            tools,
            setup: None,
            agents: None,
            catalog: std::sync::Mutex::new((Vec::new(), Vec::new())),
            own_phones: Vec::new(),
            cloud_phones: std::sync::RwLock::new(None),
            cloud: std::sync::Mutex::new(Cloud::default()),
            chats: std::sync::Mutex::new(HashMap::new()),
            generations: std::sync::atomic::AtomicU64::new(1),
            operation: Mutex::new(()),
        }))
    }
    pub fn managed(root: std::path::PathBuf) -> Self {
        let tools = Toolchain::default();
        let mut simulators = Self::new(Arc::new(SystemRunner), tools.clone());
        let inner = Arc::get_mut(&mut simulators.0).unwrap();
        inner.setup = Some(setup::DeviceSetup::system(root.clone(), tools.clone()));
        inner.agents = Some(agents::Agents::new(root, tools));
        if let Some(client) = zuse_revyl::Client::from_env() {
            inner.own_phones.push(Arc::new(client));
        }
        if let Some(client) = simcloud::Client::from_env() {
            inner.own_phones.push(Arc::new(client));
        }
        simulators
    }
    #[cfg(test)]
    fn with_own_phones(mut self, host: Arc<dyn phones::PhoneHost>) -> Self {
        Arc::get_mut(&mut self.0).unwrap().own_phones.push(host);
        self
    }
    /// Zuse cloud phones for the account now signed in (`None` after sign-out). Running
    /// phones keep the host that started them, so they can still be stopped.
    pub fn set_cloud_phones(&self, host: Option<Arc<dyn phones::PhoneHost>>) {
        *self
            .0
            .cloud_phones
            .write()
            .unwrap_or_else(|e| e.into_inner()) = host;
        let mut cloud = self.cloud();
        cloud.devices.clear();
        cloud.errors.clear();
        cloud.fetched = None;
    }
    /// One host per provider, in the order the catalog lists them.
    fn phone_hosts(&self) -> Vec<Arc<dyn phones::PhoneHost>> {
        let mut hosts = self.0.own_phones.clone();
        let cloud = self.0.cloud_phones.read();
        if let Some(cloud) = &*cloud.unwrap_or_else(|e| e.into_inner())
            && hosts.iter().all(|h| h.provider() != cloud.provider())
        {
            hosts.insert(0, cloud.clone());
        }
        hosts
    }
    fn cloud(&self) -> std::sync::MutexGuard<'_, Cloud> {
        self.0.cloud.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Stops every phone whose chat session is gone. Called after any path that drops sessions.
    fn reap_phones(&self) {
        let chats = self.chats();
        let mut cloud = self.cloud();
        let orphaned: Vec<SessionKey> = cloud
            .phones
            .keys()
            .filter(|(chat, device)| {
                !chats
                    .get(chat)
                    .is_some_and(|c| c.sessions.contains_key(device))
            })
            .cloned()
            .collect();
        for key in orphaned {
            if let Some(phone) = cloud.phones.remove(&key) {
                phones::stop_detached(phone.host, phone.handle);
            }
        }
    }
    async fn refresh_cloud(&self) {
        let hosts = self.phone_hosts();
        if hosts.is_empty()
            || self
                .cloud()
                .fetched
                .is_some_and(|at| at.elapsed() < CLOUD_CATALOG_TTL)
        {
            return;
        }
        let catalogs = futures::future::join_all(hosts.iter().map(|host| host.targets()));
        let catalogs = tokio::select! {biased;
            _=self.stopped()=>return,
            catalogs=catalogs=>catalogs
        };
        let mut cloud = self.cloud();
        cloud.fetched = Some(Instant::now());
        cloud.errors.clear();
        let known = std::mem::take(&mut cloud.devices);
        for (host, catalog) in hosts.iter().zip(catalogs) {
            let provider = host.provider();
            match catalog {
                Ok(targets) => cloud
                    .devices
                    .extend(targets.iter().map(|t| phones::device(provider, t))),
                Err(error) => {
                    // Keep offering what this provider listed last time.
                    let listed = known
                        .iter()
                        .filter(|d| phones::parse_id(&d.id).is_some_and(|(p, _)| p == provider));
                    cloud.devices.extend(listed.cloned());
                    tracing::warn!(?provider, error = %format!("{error:#}"), "cloud phone catalog unavailable");
                    let error = format!("{error:#}");
                    if !cloud.errors.contains(&error) {
                        cloud.errors.push(error);
                    }
                }
            }
        }
    }
    fn sync_setup(&self) {
        if let Some(setup) = &self.0.setup {
            let chats = self.chats();
            if self.is_stopped() {
                setup.stop();
                return;
            }
            setup.configure(
                chats.values().any(|c| c.enabled),
                chats.values().any(|c| c.enabled && c.agent_access),
            );
        }
    }
    pub fn preferences(&self, chat_id: &str) -> (bool, bool) {
        self.chats()
            .get(chat_id)
            .map(|c| (c.enabled, c.agent_access))
            .unwrap_or_default()
    }
    fn chats(&self) -> std::sync::MutexGuard<'_, HashMap<String, Chat>> {
        self.0.chats.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn next_generation(&self) -> u64 {
        self.0
            .generations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
    pub fn forget_chat(&self, chat_id: &str) {
        self.chats().remove(chat_id);
        self.reap_phones();
        if let Some(agents) = &self.0.agents {
            agents.revoke_chat(chat_id);
        }
        self.reconcile_setup();
    }
    pub fn retain_chats(&self, ids: &std::collections::HashSet<String>) {
        self.chats().retain(|id, _| ids.contains(id));
        self.reap_phones();
        if let Some(agents) = &self.0.agents {
            agents.retain(ids);
        }
        self.reconcile_setup();
    }
    fn reconcile_setup(&self) {
        if let Some(setup) = &self.0.setup {
            let chats = self.chats();
            if !chats.values().any(|c| c.enabled) {
                setup.stop();
            } else if !chats.values().any(|c| c.enabled && c.agent_access) {
                setup.revoke_agents();
            }
        }
    }
    fn is_stopped(&self) -> bool {
        *self.0.stop.borrow()
    }
    async fn stopped(&self) {
        let mut stop = self.0.stop.subscribe();
        let _ = stop.wait_for(|stopped| *stopped).await;
    }
    pub fn shutdown(&self) {
        self.0.stop.send_replace(true);
        self.chats().clear();
        self.reap_phones();
        if let Some(agents) = &self.0.agents {
            agents.shutdown();
        }
        if let Some(setup) = &self.0.setup {
            setup.stop();
        }
    }
    async fn command(&self, program: &str, args: &[String], timeout: Duration) -> Result<Vec<u8>> {
        tokio::select! {biased;
            _=self.stopped()=>bail!("Simulator host stopped"),
            result=self.0.runner.run(program,args,timeout)=>result
        }
    }
    async fn run(&self, program: &str, args: &[&str]) -> Result<Vec<u8>> {
        self.command(
            program,
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            COMMAND_TIMEOUT,
        )
        .await
    }
    async fn simctl(&self, args: &[&str]) -> Result<Vec<u8>> {
        ensure!(self.0.tools.macos, "iOS Simulator requires macOS and Xcode");
        let mut full = vec!["simctl"];
        full.extend_from_slice(args);
        self.run(&self.0.tools.xcrun, &full).await
    }
    async fn adb(&self, serial: &str, args: &[&str]) -> Result<Vec<u8>> {
        ensure!(
            emulator_serial(serial),
            "Only Android emulators are supported"
        );
        let mut full = vec!["-s", serial];
        full.extend_from_slice(args);
        self.run(&self.0.tools.adb, &full).await
    }
    pub async fn configure(&self, chat_id: &str, enabled: bool, agent_access: bool) {
        if self.is_stopped() {
            return;
        }
        let mut chats = self.chats();
        if self.is_stopped() {
            return;
        }
        let generation = self.next_generation();
        let chat = chats.entry(chat_id.into()).or_insert_with(|| Chat {
            generation,
            ..Chat::default()
        });
        chat.enabled = enabled;
        chat.agent_access = enabled && agent_access;
        if !enabled {
            chat.sessions.clear();
            chat.generation = generation;
        }
        if let Some(agents) = &self.0.agents {
            if enabled && agent_access {
                agents.allow(chat_id);
            } else {
                agents.revoke_chat(chat_id);
            }
        }
        drop(chats);
        self.reap_phones();
        self.sync_setup();
    }
    pub async fn authorize(&self, chat_id: &str, agent: bool) -> Result<()> {
        ensure!(!self.is_stopped(), "Simulator host stopped");
        let chats = self.chats();
        let chat = chats
            .get(chat_id)
            .context("Enable device support in this chat's Simulator panel")?;
        ensure!(
            chat.enabled,
            "Enable device support in this chat's Simulator panel"
        );
        ensure!(
            !agent || chat.agent_access,
            "Enable agent access in this chat's Simulator panel"
        );
        Ok(())
    }
    pub async fn state(&self, chat_id: &str) -> State {
        if self.is_stopped() {
            return State::default();
        }
        let (enabled, agents) = self.preferences(chat_id);
        if let Some(setup) = &self.0.setup {
            if !enabled {
                setup.inspect().await;
            }
        }
        let setup = self.0.setup.as_ref().map(|s| s.snapshot(agents));
        let preparing = setup.as_ref().is_some_and(|s| {
            enabled
                && (s.status != zuse_protocol::simulators::SetupStatus::Ready
                    || agents && s.agent_status != zuse_protocol::simulators::AgentStatus::Ready)
        });
        if !preparing {
            let catalog = self.discover().await;
            *self.0.catalog.lock().unwrap() = catalog;
        }
        // An own key says cloud phones exist here; for an account, only its catalog does.
        if enabled || self.0.own_phones.is_empty() {
            self.refresh_cloud().await;
        }
        self.snapshot(chat_id)
    }
    /// Mutation replies must remain immediate even if host discovery is slow.
    pub fn snapshot(&self, chat_id: &str) -> State {
        if self.is_stopped() {
            return State::default();
        }
        let (enabled, agent_access, mut sessions) = {
            let chats = self.chats();
            let chat = chats.get(chat_id);
            (
                chat.is_some_and(|c| c.enabled),
                chat.is_some_and(|c| c.agent_access),
                chat.map(|c| c.sessions.values().cloned().collect::<Vec<Device>>())
                    .unwrap_or_default(),
            )
        };
        sessions.sort_by(|a, b| a.id.cmp(&b.id));
        let (mut requirements, mut devices) = self.0.catalog.lock().unwrap().clone();
        let mut cloud_error = None;
        if enabled {
            let cloud = self.cloud();
            // A catalog can't know what runs; this chat's open phones do.
            devices.extend(cloud.devices.iter().cloned().map(|mut device| {
                device.booted = sessions.iter().any(|s| s.id == device.id);
                device
            }));
            if !cloud.errors.is_empty() {
                let error = format!("Cloud phones are unavailable: {}", cloud.errors.join("; "));
                for platform in [Platform::Ios, Platform::Android] {
                    requirements.push(requirement(platform, false, &error));
                }
                cloud_error = Some(error);
            }
        }
        let setup = self.0.setup.as_ref().map(|s| s.snapshot(agent_access));
        State {
            enabled,
            agent_access,
            cloud_phones: !self.0.own_phones.is_empty() || !self.cloud().devices.is_empty(),
            cloud_error,
            sessions,
            requirements,
            devices,
            setup,
        }
    }
    async fn discover(&self) -> (Vec<Requirement>, Vec<Device>) {
        let mut requirements = Vec::new();
        let mut devices = Vec::new();
        if self.0.tools.macos {
            match self.simctl(&["list", "devices", "available", "--json"]).await.and_then(|b| parse_ios(&b)) {
                Ok(found) => {
                    requirements.push(requirement(Platform::Ios, true, "Xcode simulator tools available"));
                    if found.is_empty() { requirements.push(requirement(Platform::Ios, false, "Install an iOS runtime and create a simulator in Xcode → Settings → Components")); }
                    devices.extend(found);
                }
                Err(error) => requirements.push(requirement(Platform::Ios, false, &format!("Install Xcode, select it with xcode-select, and complete first launch: {error}"))),
            }
            if self.0.setup.is_none() {
                let input = self.run(&self.0.tools.idb, &["--help"]).await.is_ok();
                requirements.push(requirement(Platform::Ios, input, if input { "idb input helper available" } else { "For touch and typing, install idb and idb_companion: https://fbidb.io/docs/installation/" }));
            }
        } else {
            requirements.push(requirement(
                Platform::Ios,
                false,
                "iOS Simulator requires a Mac with Xcode; Android is available on this host",
            ));
        }
        let adb = self.run(&self.0.tools.adb, &["version"]).await;
        requirements.push(requirement(Platform::Android, adb.is_ok(), if adb.is_ok() { "Android Platform-Tools available" } else { "Install Android SDK Platform-Tools; set ANDROID_HOME or ANDROID_SDK_ROOT, or add adb to PATH" }));
        let avds = self.run(&self.0.tools.emulator, &["-list-avds"]).await;
        match avds {
            Ok(bytes) => {
                let names = lines(&bytes);
                requirements.push(requirement(Platform::Android, true, "Android emulator available"));
                if names.is_empty() { requirements.push(requirement(Platform::Android, false, "Create a virtual device in Android Studio → Device Manager, or use avdmanager")); }
                let running = match self.android_running().await {
                    Ok(running) => running,
                    Err(error) => {
                        requirements.push(requirement(Platform::Android,false,&format!("Could not query running emulators: {error}")));
                        HashMap::new()
                    }
                };
                devices.extend(names.into_iter().filter(|n| adb.is_ok() && valid_avd(n)).map(|name| {
                    let serial = running.get(&name).cloned();
                    Device { id: format!("android:{name}"), name, platform: Platform::Android, runtime: "Android AVD".into(), booted: serial.is_some(), serial, cloud: false }
                }));
            }
            Err(_) => requirements.push(requirement(Platform::Android, false, "Install Android Emulator in Android Studio → SDK Manager → SDK Tools; set ANDROID_HOME or ANDROID_SDK_ROOT")),
        }
        // AVD manager is optional when Android Studio creates the AVDs.
        if self
            .run(&self.0.tools.avdmanager, &["list", "avd", "-c"])
            .await
            .is_err()
        {
            requirements.push(requirement(Platform::Android, false, "Optional: install a compatible JDK (JAVA_HOME/PATH) and Android SDK Command-line Tools for avdmanager; Android Studio can manage devices instead"));
        }
        devices.sort_by(|a, b| {
            let platform = |p| if p == Platform::Ios { 0 } else { 1 };
            let version = |s: &str| {
                s.split(|c: char| !c.is_ascii_digit())
                    .filter_map(|n| n.parse::<u32>().ok())
                    .collect::<Vec<_>>()
            };
            platform(a.platform)
                .cmp(&platform(b.platform))
                .then_with(|| version(&b.runtime).cmp(&version(&a.runtime)))
                .then_with(|| a.name.cmp(&b.name))
        });
        (requirements, devices)
    }
    async fn android_running(&self) -> Result<HashMap<String, String>> {
        let bytes = self.run(&self.0.tools.adb, &["devices"]).await?;
        let mut running = HashMap::new();
        for line in String::from_utf8_lossy(&bytes).lines() {
            let mut fields = line.split_whitespace();
            if let (Some(serial), Some("device")) = (fields.next(), fields.next()) {
                if !emulator_serial(serial) {
                    continue;
                }
                if let Ok(name) = self.adb(serial, &["emu", "avd", "name"]).await {
                    if let Some(name) = lines(&name).first().filter(|n| valid_avd(n)) {
                        running.insert(name.clone(), serial.into());
                    }
                }
            }
        }
        Ok(running)
    }
    pub async fn open(&self, target: &Target, agent: bool) -> Result<Device> {
        if phones::is_cloud(&target.device_id) {
            return self.open_cloud(target, agent).await;
        }
        let _operation = self.0.operation.lock().await;
        self.authorize(&target.chat_id, agent).await?;
        let mut device = self
            .discover()
            .await
            .1
            .into_iter()
            .find(|d| d.id == target.device_id)
            .context("Device not found; refresh the simulator list")?;
        if let Some(setup) = &self.0.setup {
            if device.platform == Platform::Ios || !device.booted {
                tokio::select! {biased;
                    _=self.stopped()=>bail!("Simulator host stopped"),
                    result=setup.boot(device.platform, &device.id, &device.name)=>result?
                }
                device.booted = true;
            }
        }
        match device.platform {
            Platform::Ios => {
                if !device.booted {
                    self.simctl(&["boot", &device.id]).await?;
                }
                self.command(
                    &self.0.tools.xcrun,
                    &["simctl", "bootstatus", &device.id, "-b"]
                        .map(String::from)
                        .to_vec(),
                    BOOT_TIMEOUT,
                )
                .await?;
                device.booted = true;
            }
            Platform::Android => {
                self.run(&self.0.tools.adb, &["version"]).await?;
                if device.serial.is_none() && self.0.setup.is_none() {
                    let args = ["-avd", &device.name, "-no-window", "-no-audio"]
                        .map(String::from)
                        .to_vec();
                    tokio::select! {biased;
                        _=self.stopped()=>bail!("Simulator host stopped"),
                        result=self.0.runner.start(&self.0.tools.emulator,&args)=>result?
                    }
                }
                let ready = async {
                    loop {
                        if let Some(serial) =
                            self.android_running().await?.get(&device.name).cloned()
                        {
                            if let Ok(complete) = self
                                .adb(&serial, &["shell", "getprop", "sys.boot_completed"])
                                .await
                            {
                                if String::from_utf8_lossy(&complete).trim() == "1" {
                                    return Ok::<_, anyhow::Error>(serial);
                                }
                            }
                        }
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                };
                device.serial = Some(tokio::time::timeout(BOOT_TIMEOUT, ready).await.context("Emulator boot timed out; check hardware acceleration, SDK licenses, and the AVD in Android Studio")??);
                device.booted = true;
            }
        }
        if agent && let Some(agents) = &self.0.agents {
            self.authorize(&target.chat_id, true).await?;
            ensure!(
                self.0
                    .setup
                    .as_ref()
                    .is_some_and(|s| s.snapshot(true).agent_status
                        == zuse_protocol::simulators::AgentStatus::Ready),
                "Finish installing agent tools in the Simulator pane"
            );
            tokio::select! {biased;_=self.stopped()=>bail!("Simulator host stopped"),result=agents.prepare(target,&device)=>result?};
        }
        let mut chats = self.chats();
        let chat = chats
            .get_mut(&target.chat_id)
            .context("Device session closed while booting")?;
        ensure!(
            chat.enabled && (!agent || chat.agent_access),
            "Device access was revoked while booting"
        );
        chat.sessions.insert(device.id.clone(), device.clone());
        Ok(device)
    }
    /// Cloud phones skip the host operation lock: they run no host processes, and a start
    /// can take minutes. Duplicate starts for one chat session are refused instead.
    async fn open_cloud(&self, target: &Target, agent: bool) -> Result<Device> {
        self.authorize(&target.chat_id, agent).await?;
        let (provider, phone_target) =
            phones::parse_id(&target.device_id).context("Invalid cloud phone id")?;
        let host = self
            .phone_hosts()
            .into_iter()
            .find(|host| host.provider() == provider)
            .context(provider.setup_hint())?;
        let key: SessionKey = (target.chat_id.clone(), target.device_id.clone());
        self.refresh_cloud().await;
        // Check for an open session and reserve the start in one step, so two opens
        // can't both start a phone. Lock order: `chats` before `cloud`.
        let (generation, mut device, reservation) = {
            let chats = self.chats();
            let chat = chats
                .get(&target.chat_id)
                .filter(|c| c.enabled && (!agent || c.agent_access))
                .context("Enable device support in this chat's Simulator panel")?;
            if let Some(device) = chat.sessions.get(&target.device_id) {
                return Ok(device.clone());
            }
            let mut cloud = self.cloud();
            let device = cloud
                .devices
                .iter()
                .find(|d| d.id == target.device_id)
                .cloned()
                .context("Cloud phone not found; refresh the device list")?;
            ensure!(
                cloud.starting.insert(key.clone()),
                "This cloud phone is already starting"
            );
            (
                chat.generation,
                device,
                Reservation(self.clone(), key.clone()),
            )
        };
        // Dropping this future (a closed connection) stops the phone through the
        // host's own guard and releases the reservation.
        let started = tokio::select! {biased;
            _=self.stopped()=>Err(anyhow::anyhow!("Simulator host stopped")),
            result=host.start(&target.chat_id, &phone_target)=>result
        };
        let opened = started?;
        let mut chats = self.chats();
        // A close or disable since the start was admitted changes the generation.
        let Some(chat) = chats.get_mut(&target.chat_id).filter(|c| {
            c.generation == generation
                && c.enabled
                && (!agent || c.agent_access)
                && !self.is_stopped()
        }) else {
            drop(chats);
            phones::stop_detached(host, opened.handle);
            bail!("The chat closed or device access was revoked while the cloud phone started");
        };
        device.booted = true;
        chat.sessions.insert(device.id.clone(), device.clone());
        self.cloud().phones.insert(
            key,
            phones::Phone {
                host,
                handle: opened.handle,
                platform: phone_target.platform,
                screen: opened.screen,
                frame: None,
                last_tap: None,
            },
        );
        drop(chats);
        drop(reservation);
        Ok(device)
    }
    fn phone(&self, target: &Target) -> Result<phones::Phone> {
        let phone = self
            .cloud()
            .phones
            .get(&(target.chat_id.clone(), target.device_id.clone()))
            .cloned()
            .context("Open this cloud phone in this chat first")?;
        Ok(phone)
    }
    fn update_phone(&self, target: &Target, update: impl FnOnce(&mut phones::Phone)) {
        if let Some(phone) = self
            .cloud()
            .phones
            .get_mut(&(target.chat_id.clone(), target.device_id.clone()))
        {
            update(phone);
        }
    }
    async fn capture_cloud(&self, target: &Target) -> Result<Frame> {
        let phone = self.phone(target)?;
        let bytes = tokio::select! {biased;
            _=self.stopped()=>bail!("Simulator host stopped"),
            result=phone.host.screenshot(&phone.handle)=>result?
        };
        let (width, height) = png_size(&bytes)?;
        self.update_phone(target, |p| p.frame = Some((width, height)));
        Ok(Frame {
            data: STANDARD.encode(bytes),
            mime_type: "image/png".into(),
            width,
            height,
        })
    }
    async fn input_cloud(&self, target: &Target, input: Input) -> Result<()> {
        let phone = self.phone(target)?;
        let (action, body) = match input {
            Input::Tap { x, y } => {
                let frame = match phone.frame {
                    Some(frame) => frame,
                    None => {
                        let frame = self.capture_cloud(target).await?;
                        (frame.width, frame.height)
                    }
                };
                let (x, y) = phones::tap_point(&phone, frame, x, y);
                phone
                    .host
                    .act(&phone.handle, "tap", Some(serde_json::json!({"x":x,"y":y})))
                    .await?;
                self.update_phone(target, |p| p.last_tap = Some((x, y)));
                return Ok(());
            }
            Input::Text { text } => {
                let (x, y) = phone
                    .last_tap
                    .context("Tap the text field before typing on a cloud phone")?;
                (
                    "input",
                    Some(serde_json::json!({"x":x,"y":y,"text":text,"clear_first":false})),
                )
            }
            Input::Home => ("go_home", None),
            Input::Back => {
                ensure!(
                    phone.platform == Platform::Android,
                    "Back is available on Android only"
                );
                ("back", None)
            }
            Input::Recents => bail!("Recents is not available on cloud phones"),
        };
        tokio::select! {biased;
            _=self.stopped()=>bail!("Simulator host stopped"),
            result=phone.host.act(&phone.handle, action, body)=>result
        }
    }
    /// Installs a build from a URL on an opened cloud phone, then launches it when asked.
    pub async fn install(
        &self,
        target: &Target,
        app_url: &str,
        bundle_id: Option<&str>,
        agent: bool,
    ) -> Result<()> {
        ensure!(
            phones::is_cloud(&target.device_id),
            "device_install supports cloud phones only"
        );
        let url = reqwest::Url::parse(app_url).context("appUrl must be a URL")?;
        ensure!(url.scheme() == "https", "appUrl must use https");
        self.session(target, agent).await?;
        let phone = self.phone(target)?;
        phone
            .host
            .act(
                &phone.handle,
                "install",
                Some(serde_json::json!({"app_url":app_url})),
            )
            .await?;
        if let Some(bundle_id) = bundle_id.filter(|b| !b.trim().is_empty()) {
            phone
                .host
                .act(
                    &phone.handle,
                    "launch",
                    Some(serde_json::json!({"bundle_id":bundle_id})),
                )
                .await?;
        }
        self.authorize(&target.chat_id, agent).await
    }
    async fn session(&self, target: &Target, agent: bool) -> Result<Device> {
        self.authorize(&target.chat_id, agent).await?;
        let device = self
            .chats()
            .get(&target.chat_id)
            .and_then(|c| c.sessions.get(&target.device_id))
            .cloned()
            .context("Open this device in this chat first")?;
        Ok(device)
    }
    async fn verify_device(&self, device: &Device) -> Result<()> {
        if device.platform == Platform::Android {
            let serial = device.serial.as_deref().context("Emulator has no serial")?;
            let name = self.adb(serial, &["emu", "avd", "name"]).await?;
            ensure!(
                lines(&name).first() == Some(&device.name),
                "Emulator serial now belongs to another AVD; reconnect the intended device"
            );
        }
        Ok(())
    }
    /// Release viewers after any in-flight boot, without powering off the device.
    pub async fn close_chat(&self, chat_id: &str) {
        if let Some(agents) = &self.0.agents {
            agents.close_chat(chat_id);
        }
        let _operation = self.0.operation.lock().await;
        if let Some(agents) = &self.0.agents {
            agents.close_chat(chat_id);
        }
        let generation = self.next_generation();
        if let Some(chat) = self.chats().get_mut(chat_id) {
            chat.sessions.clear();
            chat.generation = generation;
        }
        self.reap_phones();
    }
    pub async fn close(&self, target: &Target, shutdown: bool, agent: bool) -> Result<()> {
        self.authorize(&target.chat_id, agent).await?;
        if phones::is_cloud(&target.device_id) {
            // A running cloud phone is billed, so closing it always stops it.
            self.session(target, agent).await?;
            let stopped = match self.phone(target) {
                Ok(phone) => phone.host.stop(&phone.handle).await,
                Err(_) => Ok(()),
            };
            if let Some(chat) = self.chats().get_mut(&target.chat_id) {
                chat.sessions.remove(&target.device_id);
            }
            self.cloud()
                .phones
                .remove(&(target.chat_id.clone(), target.device_id.clone()));
            return stopped.context("The provider did not confirm the phone stopped");
        }
        if let Some(agents) = &self.0.agents {
            agents.close(target);
        }
        let _operation = self.0.operation.lock().await;
        let device = self.session(target, agent).await?;
        if shutdown {
            self.verify_device(&device).await?;
            ensure!(
                !self
                    .chats()
                    .iter()
                    .any(|(id, c)| id != &target.chat_id
                        && c.sessions.contains_key(&target.device_id)),
                "Device is also open in another chat; close this viewer without shutting down"
            );
            if let Some(setup) = &self.0.setup {
                setup.shutdown_device(&device).await?;
            } else {
                match device.platform {
                    Platform::Ios => {
                        self.simctl(&["shutdown", &device.id]).await?;
                    }
                    Platform::Android => {
                        self.adb(
                            device.serial.as_deref().context("Emulator has no serial")?,
                            &["emu", "kill"],
                        )
                        .await?;
                    }
                }
            }
        }
        if let Some(agents) = &self.0.agents {
            agents.close(target);
        }
        if let Some(chat) = self.chats().get_mut(&target.chat_id) {
            chat.sessions.remove(&target.device_id);
        }
        Ok(())
    }
    pub async fn screenshot(&self, target: &Target, agent: bool) -> Result<Frame> {
        if phones::is_cloud(&target.device_id) {
            self.session(target, agent).await?;
            return self.capture_cloud(target).await;
        }
        let _operation = self.0.operation.lock().await;
        let device = self.session(target, agent).await?;
        self.capture(&device).await
    }
    async fn capture(&self, device: &Device) -> Result<Frame> {
        self.verify_device(device).await?;
        let bytes = match device.platform {
            Platform::Ios => {
                self.simctl(&["io", &device.id, "screenshot", "--type=png", "-"])
                    .await?
            }
            Platform::Android => {
                self.adb(
                    device.serial.as_deref().context("Emulator has no serial")?,
                    &["exec-out", "screencap", "-p"],
                )
                .await?
            }
        };
        let (width, height) = png_size(&bytes)?;
        Ok(Frame {
            data: STANDARD.encode(bytes),
            mime_type: "image/png".into(),
            width,
            height,
        })
    }
    pub async fn input(&self, target: &Target, input: Input, agent: bool) -> Result<()> {
        validate_input(&input)?;
        if phones::is_cloud(&target.device_id) {
            self.session(target, agent).await?;
            self.input_cloud(target, input).await?;
            return self.authorize(&target.chat_id, agent).await;
        }
        let _operation = self.0.operation.lock().await;
        let device = self.session(target, agent).await?;
        self.verify_device(&device).await?;
        if agent && let Some(agents) = &self.0.agents {
            ensure!(
                self.0.setup.as_ref().is_some_and(|s| {
                    let state = s.snapshot(true);
                    state.status == zuse_protocol::simulators::SetupStatus::Ready
                        && state.agent_status == zuse_protocol::simulators::AgentStatus::Ready
                }),
                "Finish installing agent tools in the Simulator pane"
            );
            let args = match &input {
                Input::Tap { x, y } => {
                    let frame = self.capture(&device).await?;
                    let scale = if device.platform == Platform::Ios {
                        let bytes = self
                            .simctl(&["getenv", &device.id, "SIMULATOR_MAINSCREEN_SCALE"])
                            .await?;
                        let scale = std::str::from_utf8(&bytes)?.trim().parse::<f64>()?;
                        ensure!(
                            scale.is_finite() && (1.0..=4.0).contains(&scale),
                            "Invalid simulator display scale"
                        );
                        scale
                    } else {
                        1.
                    };
                    vec![
                        "click".into(),
                        (x * (frame.width as f64 / scale - 1.).max(0.))
                            .round()
                            .to_string(),
                        (y * (frame.height as f64 / scale - 1.).max(0.))
                            .round()
                            .to_string(),
                    ]
                }
                Input::Text { text } => vec!["type".into(), "--".into(), text.clone()],
                Input::Home => vec!["home".into()],
                Input::Back => vec!["back".into(), "--system".into()],
                Input::Recents => vec!["app-switcher".into()],
            };
            tokio::select! {biased;_=self.stopped()=>bail!("Simulator host stopped"),result=agents.input(target,&device,args)=>result?};
            self.authorize(&target.chat_id, true).await?;
            return Ok(());
        }
        if device.platform == Platform::Ios
            && let Some(setup) = &self.0.setup
        {
            tokio::select! {biased;
                _=self.stopped()=>bail!("Simulator host stopped"),
                result=tokio::time::timeout(Duration::from_secs(30),setup.ios_input(&device.id,&input))=>result.context("Simulator input timed out")??
            }
            self.authorize(&target.chat_id, agent).await?;
            return Ok(());
        }
        let args = match input {
            Input::Tap { x, y } => {
                let frame = self.capture(&device).await?;
                let scale = if device.platform == Platform::Ios {
                    let bytes = self
                        .simctl(&["getenv", &device.id, "SIMULATOR_MAINSCREEN_SCALE"])
                        .await?;
                    let scale: f64 = std::str::from_utf8(&bytes)?
                        .trim()
                        .parse()
                        .context("Could not read simulator display scale")?;
                    ensure!(
                        scale.is_finite() && (1.0..=4.0).contains(&scale),
                        "Invalid simulator display scale"
                    );
                    scale
                } else {
                    1.0
                };
                vec![
                    "tap".into(),
                    (x * (frame.width as f64 / scale - 1.0).max(0.0))
                        .round()
                        .to_string(),
                    (y * (frame.height as f64 / scale - 1.0).max(0.0))
                        .round()
                        .to_string(),
                ]
            }
            Input::Text { text } => {
                if device.platform == Platform::Android {
                    ensure!(
                        text.chars().all(|c| c.is_ascii() && !c.is_ascii_control())
                            && !text.contains('%'),
                        "Android typing supports printable ASCII without %. Paste Unicode through your app or an input method instead"
                    );
                    vec!["text".into(), shell_quote(&text.replace(' ', "%s"))]
                } else {
                    ensure!(
                        text.chars()
                            .all(|c| c.is_ascii() && (!c.is_ascii_control() || c == '\n')),
                        "iOS idb typing supports ASCII; Unicode input requires an app input method"
                    );
                    vec!["text".into(), text]
                }
            }
            Input::Home => vec!["button".into(), "HOME".into()],
            Input::Back => {
                ensure!(
                    device.platform == Platform::Android,
                    "Back is available on Android only"
                );
                vec!["keyevent".into(), "4".into()]
            }
            Input::Recents => {
                ensure!(
                    device.platform == Platform::Android,
                    "Recents is available on Android only"
                );
                vec!["keyevent".into(), "187".into()]
            }
        };
        match device.platform {
            Platform::Ios => {
                let mut args = args;
                let command = args.remove(0);
                let mut full = vec![
                    "ui".into(),
                    command,
                    "--udid".into(),
                    device.id,
                    "--".into(),
                ];
                full.extend(args);
                self.command(&self.0.tools.idb, &full, COMMAND_TIMEOUT).await.context("iOS input requires idb and a connected idb_companion for this UDID; see https://fbidb.io/docs/installation/")?;
            }
            Platform::Android => {
                let args = if args.first().is_some_and(|a| a == "button") {
                    vec!["keyevent".into(), "3".into()]
                } else {
                    args
                };
                let mut full = vec!["shell", "input"];
                full.extend(args.iter().map(String::as_str));
                self.adb(
                    device.serial.as_deref().context("Emulator has no serial")?,
                    &full,
                )
                .await?;
            }
        }
        Ok(())
    }
}
fn requirement(platform: Platform, ready: bool, message: &str) -> Requirement {
    Requirement {
        platform,
        ready,
        message: message.into(),
    }
}
fn lines(bytes: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "OK")
        .map(str::to_owned)
        .collect()
}
fn valid_avd(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
        && !name.starts_with('-')
}
fn emulator_serial(serial: &str) -> bool {
    serial
        .strip_prefix("emulator-")
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}
fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}
pub fn validate_input(input: &Input) -> Result<()> {
    match input {
        Input::Tap { x, y } => ensure!(
            x.is_finite() && y.is_finite() && (0.0..=1.0).contains(x) && (0.0..=1.0).contains(y),
            "Tap coordinates must be finite and between 0 and 1"
        ),
        Input::Text { text } => ensure!(
            text.len() <= 4096 && !text.contains('\0'),
            "Device text must be at most 4096 bytes without NUL"
        ),
        _ => {}
    }
    Ok(())
}
pub fn png_size(bytes: &[u8]) -> Result<(u32, u32)> {
    ensure!(
        bytes.len() >= 33
            && bytes.len() <= MAX_PNG_BYTES
            && &bytes[..8] == b"\x89PNG\r\n\x1a\n"
            && &bytes[12..16] == b"IHDR",
        "Device returned an invalid PNG screenshot"
    );
    let width = u32::from_be_bytes(bytes[16..20].try_into()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into()?);
    ensure!(
        width > 0
            && height > 0
            && width <= 8192
            && height <= 8192
            && u64::from(width) * u64::from(height) <= 32_000_000,
        "Device screenshot dimensions exceed the limit"
    );
    Ok((width, height))
}
fn parse_ios(bytes: &[u8]) -> Result<Vec<Device>> {
    let json: serde_json::Value = serde_json::from_slice(bytes)?;
    let groups = json["devices"]
        .as_object()
        .context("Invalid simctl device catalog")?;
    let mut devices = Vec::new();
    for (runtime, rows) in groups {
        if !runtime.contains(".iOS-") {
            continue;
        }
        for row in rows.as_array().context("Invalid simctl runtime")? {
            if row["isAvailable"] != true {
                continue;
            }
            let Some(id) = row["udid"].as_str().filter(|id| {
                id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
            }) else {
                continue;
            };
            devices.push(Device {
                id: id.into(),
                name: row["name"].as_str().unwrap_or("iOS Simulator").into(),
                platform: Platform::Ios,
                runtime: runtime
                    .rsplit('.')
                    .next()
                    .unwrap_or(runtime)
                    .replace('-', " "),
                booted: row["state"] == "Booted",
                serial: None,
                cloud: false,
            });
        }
    }
    Ok(devices)
}
#[cfg(test)]
mod cloud_phone_tests;
#[cfg(test)]
mod revyl_tests;
#[cfg(test)]
mod simcloud_tests;
#[cfg(test)]
mod tests;
