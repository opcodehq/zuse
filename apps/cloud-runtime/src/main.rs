//! Always-on Linux workspace guest, using the existing Rust engine and tools.
mod secret_logs;
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use std::{path::PathBuf, sync::Arc};
use tokio_util::sync::CancellationToken;
use zuse_cloud_runtime::{Authority, DataLock, Identity, IdentityBinding, Storage, supervisor};
use zuse_engine::{EngineCore, EngineProfile, InstanceLock, default_registry};
use zuse_protocol::{
    HarnessId, SandboxLevel,
    cloud::{CloudRuntimeBootstrap, CloudRuntimeMode},
    cloud_computers::{PreparationStage, PreparationStepState},
};
use zuse_rpc::{RpcService, methods};

mod active;
mod agent_warmup;
mod early_ingress;
mod early_start;

#[derive(Parser)]
#[command(
    name = "zuse-cloud-runtime",
    version,
    about = "Run an enrolled Rust cloud workspace"
)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,
    #[arg(long, env = "ZUSE_CLOUD_WORKSPACE_ID")]
    workspace_id: Option<String>,
    #[arg(long, env = "ZUSE_API_URL")]
    api_url: Option<String>,
    #[arg(long, env = "ZUSE_USER_DATA")]
    data_dir: Option<PathBuf>,
    #[arg(long, env = "ZUSE_CLOUD_WORKSPACE_ROOT")]
    workspace_root: Option<PathBuf>,
    #[arg(long, env = "ZUSE_STORAGE_INCARNATION_ID")]
    storage_incarnation_id: Option<String>,
    #[arg(long, env = "ZUSE_RUNTIME_GENERATION")]
    generation: Option<i64>,
    #[arg(long, env = "ZUSE_RUNTIME_BOOT_TOKEN_FILE")]
    boot_token_file: Option<PathBuf>,
    #[arg(long, default_value_t = 27654)]
    ipc_port: u16,
    #[arg(long, default_value_t = false)]
    test_harness: bool,
}
#[derive(Subcommand)]
enum Command {
    /// Wait for this computer's checkout, branch and required setup; no API polling.
    WorkspaceWait {
        #[arg(long, default_value_t = 900, value_parser = clap::value_parser!(u64).range(1..=3600))]
        timeout_seconds: u64,
    },
    /// Report implementation protocols and this binary hash without enrolling.
    RuntimeCapabilities,
    /// Print the capabilities this binary advertises at bootstrap (JSON array).
    BootstrapCapabilities,
    /// Report project-cache protocol without enrolling or preparing anything.
    ProjectCacheCapabilities,
    /// Exact identity-fenced native network transport recovery; no engine boot.
    #[cfg(target_os = "linux")]
    NativeSockets {
        #[arg(value_parser=["capture","reset"])]
        operation: String,
    },
    /// Notify an existing parked runtime; exit3 means a cold retained start is needed.
    #[cfg(unix)]
    NotifyResume {
        #[arg(long)]
        operation_id: String,
    },
    /// Prepare a credential-free repository image in an isolated build machine.
    PrepareImage {
        #[arg(long)]
        plan: PathBuf,
    },
    /// Prepare a token-free project bundle without enrolling or starting Core.
    PrepareProjectCache {
        #[arg(long)]
        plan: PathBuf,
    },
    /// Fence a credential-free prepared image before its original snapshot.
    CaptureProjectCache {
        #[arg(long)]
        plan: PathBuf,
        #[arg(long)]
        plan_sha256: String,
        #[arg(long)]
        status: bool,
    },
    Mcp,
    /// Capture or restore a fenced workspace using its scoped archive capability.
    Recover,
    /// Keep provider DNS first with public fallbacks in /etc/resolv.conf
    /// (`apply`), or resolve a host repeatedly with zero failures (`certify`).
    CloudDns {
        #[arg(value_parser=["apply","certify"])]
        operation: String,
        #[arg(long, default_value = "github.com")]
        host: String,
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u32).range(1..=1000))]
        count: u32,
    },
}
fn main() -> Result<()> {
    let swap_token = std::env::var("ZUSE_UPDATE_SWAP_TOKEN").ok();
    // SAFETY: main has not started any threads or runtime workers yet.
    unsafe { std::env::remove_var("ZUSE_UPDATE_SWAP_TOKEN") };
    zuse_cloud_runtime::mailbox::initialize_swap_token(swap_token);
    #[cfg(all(unix, feature = "local-acceptance"))]
    if std::env::args_os().nth(1).as_deref()
        == Some(std::ffi::OsStr::new("local-github-cli-receipt"))
    {
        anyhow::ensure!(
            std::env::var_os("ZUSE_LOCAL_GH_ROOT").is_some(),
            "Local managed CLI root is required"
        );
        println!(
            "{}",
            serde_json::to_string(&zuse_cloud_runtime::github::managed_cli_receipt()?)?
        );
        return Ok(());
    }
    if std::env::args_os().count() == 2
        && std::env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new("bootstrap-capabilities"))
    {
        println!("{}", bootstrap_capabilities_json()?);
        return Ok(());
    }
    if std::env::args_os().count() == 2
        && std::env::args_os().nth(1).as_deref()
            == Some(std::ffi::OsStr::new("runtime-capabilities"))
    {
        println!(
            "{}",
            serde_json::to_string(&zuse_cloud_runtime::capabilities::current()?)?
        );
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.len() == 2 && args[0] == "native-sockets" {
            if let Some(mode) = args[1]
                .to_str()
                .filter(|v| matches!(*v, "capture" | "reset"))
            {
                return zuse_cloud_runtime::native_sockets::run_cli(mode);
            }
        }
    }

    #[cfg(unix)]
    if std::env::args_os()
        .next()
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        == Some(std::ffi::OsStr::new("zuse-grok-auth"))
    {
        use std::io::Write;
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let socket = std::env::var_os("ZUSE_GROK_AUTH_SOCKET")
                    .ok_or_else(|| anyhow::anyhow!("grok_auth_unavailable"))?;
                zuse_cloud_runtime::grok_auth::helper(
                    socket.into(),
                    std::env::var("GROK_AUTH_EXPIRED").as_deref() == Ok("1"),
                )
                .await
            })
            .map_err(|_| anyhow::anyhow!("grok_auth_unavailable"))?;
        std::io::stdout().lock().write_all(&result)?;
        return Ok(());
    }
    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("github-from-profile")) {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        std::process::exit(zuse_cloud_runtime::github::run_profile(&args)?);
    }
    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("github-cli")) {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        ensure!(
            args.len() >= 6
                && args[1] == "--socket"
                && args[3] == "--repository"
                && args[5] == "--",
            "github_cli_arguments_invalid"
        );
        let repository = args[4]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("github_repository_invalid"))?;
        let code = zuse_cloud_runtime::github::run_cli(
            std::path::Path::new(&args[2]),
            repository,
            &args[6..],
        )?;
        std::process::exit(code);
    }
    #[cfg(unix)]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("github-credential")) {
        let arguments: Vec<_> = std::env::args_os().skip(1).collect();
        ensure!(
            arguments.len() == 4 && arguments[1] == "--socket",
            "github_credential_unavailable"
        );
        let operation = arguments[3]
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("github_credential_unavailable"))?;
        return zuse_cloud_runtime::github::run_helper_cli(
            std::path::Path::new(&arguments[2]),
            operation,
        );
    }
    if zuse_engine::command_host::requested() {
        zuse_engine::command_host::run_blocking()?;
        return Ok(());
    }
    let args = Args::parse();
    // An update replaced the runtime in this process: its agents still run.
    // The other commands may be started beside someone's own children.
    #[cfg(unix)]
    if args.command.is_none() {
        zuse_cloud_runtime::updates::end_children();
    }
    let result = tokio::runtime::Builder::new_multi_thread()
        .thread_stack_size(zuse_engine::RUNTIME_STACK_SIZE)
        .enable_all()
        .build()?
        .block_on(run(args));
    #[cfg(unix)]
    if result.as_ref().is_err_and(supervisor::retryable) {
        zuse_cloud_runtime::updates::waiting_for_server(true);
    }
    // A runtime update installed a new binary (or a failed first start of one
    // restored the previous binary): replace this process in place, so the
    // resident supervisor keeps the same child and needs no relaunch.
    #[cfg(unix)]
    if let Some(next) = zuse_cloud_runtime::updates::take_exec().or_else(|| {
        result
            .is_err()
            .then(zuse_cloud_runtime::updates::failed_start)
            .flatten()
    }) {
        if let Err(error) = &result {
            tracing::warn!(%error, "Runtime failed during update probation");
        }
        return Err(zuse_cloud_runtime::updates::exec(&next).into());
    }
    result
}
/// Compact JSON array of the capabilities this binary sends at bootstrap. The
/// release pipeline records it and refuses a binary when this fails.
fn bootstrap_capabilities_json() -> Result<String> {
    Ok(serde_json::to_string(
        &zuse_cloud_runtime::identity::bootstrap_capabilities(),
    )?)
}
/// Write the account's machine instructions, skills and home files for the
/// agents. Failures are logged by code only (never content) and the task
/// continues without them.
fn apply_machine_delivery(
    directory: &std::path::Path,
    checkout: &std::path::Path,
    bootstrap: &zuse_protocol::cloud::CloudRuntimeBootstrap,
) {
    use zuse_cloud_runtime::machine;
    let Some(layout) = machine::Layout::from_env(checkout) else {
        tracing::warn!("Machine delivery skipped: no home directory");
        return;
    };
    let result = machine::from_bootstrap(&bootstrap.extra).and_then(|delivery| {
        machine::apply(
            directory,
            &layout,
            delivery.as_ref(),
            &machine::built_in_skills(),
        )
    });
    match result {
        Ok(applied) => tracing::info!(
            written = applied.written.len(),
            removed = applied.removed.len(),
            skipped = applied.skipped.len(),
            "Machine delivery applied"
        ),
        Err(error) => tracing::warn!(error = %error, "Machine delivery failed"),
    }
}
async fn run(args: Args) -> Result<()> {
    let secret_filter = Arc::new(zuse_providers::credentials::redaction::Secrets::default());
    tracing_subscriber::fmt()
        .with_writer(secret_logs::Writer::new(secret_filter.clone()))
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new(
                    "warn,zuse_cloud_runtime=info,zuse_providers::codex=info",
                )
            }),
        )
        .init();
    #[cfg(all(unix, feature = "local-acceptance"))]
    if args.command.is_none() {
        zuse_cloud_runtime::github::validate_runtime_api(args.api_url.as_deref())?;
    }
    if matches!(args.command, Some(Command::RuntimeCapabilities)) {
        println!(
            "{}",
            serde_json::to_string(&zuse_cloud_runtime::capabilities::current()?)?
        );
        return Ok(());
    }
    if matches!(args.command, Some(Command::BootstrapCapabilities)) {
        println!("{}", bootstrap_capabilities_json()?);
        return Ok(());
    }

    if let Some(Command::CloudDns {
        operation,
        host,
        count,
    }) = &args.command
    {
        let count = count.to_string();
        let arguments: Vec<&str> = match operation.as_str() {
            "apply" => vec!["apply"],
            _ => vec!["certify", "--host", host, "--count", &count],
        };
        let (code, result) = zuse_cloud_runtime::cloud_dns::run_helper(&arguments)?;
        println!("{result}");
        ensure!(code == 0, "cloud_dns_{operation}_failed");
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if let Some(Command::NativeSockets { operation }) = &args.command {
        return zuse_cloud_runtime::native_sockets::run_cli(operation);
    }
    if let Some(Command::PrepareImage { plan }) = &args.command {
        zuse_cloud_runtime::cloud_dns::ensure();
        let plan: zuse_cloud_runtime::image::ImagePlan =
            serde_json::from_slice(&std::fs::read(plan)?)?;
        let result = zuse_cloud_runtime::image::prepare(&plan)
            .map_err(|_| anyhow::anyhow!("image_preparation_failed"))?;
        println!("{}", serde_json::to_string(&result)?);
        return Ok(());
    }
    if matches!(args.command, Some(Command::ProjectCacheCapabilities)) {
        println!(
            "{}",
            serde_json::to_string(&zuse_cloud_runtime::project_cache::capabilities()?)?
        );
        return Ok(());
    }
    if let Some(Command::PrepareProjectCache { plan }) = &args.command {
        zuse_cloud_runtime::cloud_dns::ensure();
        let receipt = zuse_cloud_runtime::project_cache::prepare_cli(plan)
            .await
            .map_err(|_| anyhow::anyhow!("project_cache_preparation_failed"))?;
        println!("{}", serde_json::to_string(&receipt)?);
        return Ok(());
    }
    if let Some(Command::CaptureProjectCache {
        plan,
        plan_sha256,
        status,
    }) = &args.command
    {
        let receipt = zuse_cloud_runtime::project_cache::capture::cli(plan, plan_sha256, *status)
            .map_err(|_| anyhow::anyhow!("project_cache_capture_failed"))?;
        println!("{}", serde_json::to_string(&receipt)?);
        return Ok(());
    }
    if matches!(args.command, Some(Command::Mcp)) {
        return zuse_mcp::run(zuse_mcp::McpConfig::from_env()).await;
    }
    if matches!(args.command, Some(Command::Recover)) {
        let data = args
            .data_dir
            .ok_or_else(|| anyhow::anyhow!("runtime_data_directory_required"))?;
        let config = std::env::var("ZUSE_ARCHIVE_CONFIG")
            .map_err(|_| anyhow::anyhow!("recovery_config_required"))?;
        return match zuse_cloud_runtime::recovery::run(data, &config).await {
            Ok(outcome) => {
                println!("{}", outcome.phase());
                Ok(())
            }
            Err(error) => {
                // stderr is the helper log; the code goes to the status
                // directory's `failed` marker through the launcher.
                let failure = zuse_cloud_runtime::recovery::Failure::describe(&error, &config);
                eprintln!("recovery failed: {}", failure.message);
                if let Some(path) = std::env::var_os("ZUSE_RECOVERY_FAILURE_FILE") {
                    if let Err(error) = failure.write_code(std::path::Path::new(&path)) {
                        eprintln!("recovery: could not record the failure code: {error}");
                    }
                }
                if let Some(code) = &failure.code {
                    eprintln!("recovery failure code: {code}");
                }
                Err(anyhow::anyhow!("workspace_recovery_failed"))
            }
        };
    }
    #[cfg(unix)]
    if let Some(Command::NotifyResume { operation_id }) = &args.command {
        let wake = zuse_cloud_runtime::parking::Wake {
            workspace_id: args
                .workspace_id
                .clone()
                .ok_or_else(|| anyhow::anyhow!("workspace_id_required"))?,
            generation: args
                .generation
                .ok_or_else(|| anyhow::anyhow!("runtime_generation_required"))?,
            storage_incarnation_id: args
                .storage_incarnation_id
                .clone()
                .ok_or_else(|| anyhow::anyhow!("storage_incarnation_required"))?,
            operation_id: operation_id.clone(),
        };
        let data = args
            .data_dir
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("runtime_data_directory_required"))?;
        if zuse_cloud_runtime::parking::notify(data, &wake).await? {
            println!("runtime_wake_delivered");
            return Ok(());
        }
        std::process::exit(3);
    }
    if let Some(Command::WorkspaceWait { timeout_seconds }) = &args.command {
        zuse_cloud_runtime::workspace_wait::wait(
            args.data_dir
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("runtime_data_directory_required"))?,
            args.workspace_id
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("workspace_id_required"))?,
            args.generation
                .ok_or_else(|| anyhow::anyhow!("runtime_generation_required"))?,
            args.storage_incarnation_id
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("storage_incarnation_required"))?,
            std::time::Duration::from_secs(*timeout_seconds),
            &CancellationToken::new(),
        )
        .await?;
        println!("Workspace files, branch and required setup are ready.");
        return Ok(());
    }
    let workspace = args
        .workspace_id
        .ok_or_else(|| anyhow::anyhow!("workspace_id_required"))?;
    // Enrollment, repository setup and every model call need DNS: repair the
    // resolver before any of them, then keep it repaired.
    tokio::task::spawn_blocking(zuse_cloud_runtime::cloud_dns::ensure).await?;
    tokio::spawn(zuse_cloud_runtime::cloud_dns::maintain());
    tokio::task::spawn_blocking(zuse_cloud_runtime::package_restarts::ensure);
    // A build that runs the computer out of memory must not take the runtime
    // (and the turn) down with it.
    tokio::spawn(zuse_cloud_runtime::out_of_memory::maintain());
    // Agent work runs in its own systemd scopes, outside the supervisor's
    // service: nothing an agent runs can kill or OOM-stop the runtime with it.
    #[cfg(target_os = "linux")]
    zuse_providers::process::scope::use_system_manager();
    let authority = Authority::new(
        &args
            .api_url
            .ok_or_else(|| anyhow::anyhow!("api_url_required"))?,
    )?;
    let directory = args
        .data_dir
        .ok_or_else(|| anyhow::anyhow!("runtime_data_directory_required"))?;
    let inherited = std::env::var("ZUSE_WORKSPACE_RUNTIME_LOCK_FD")
        .ok()
        .map(|s| s.parse::<i32>())
        .transpose()?;
    let _data_lock = DataLock::acquire(&directory, inherited)?;
    let directory = std::fs::canonicalize(directory)?;
    // Recover an interrupted swap before enrollment. Staged releases are
    // confirmed and prepared by the background poller while serving work.
    #[cfg(unix)]
    if let Some(next) = zuse_cloud_runtime::updates::cold_boot(&directory) {
        zuse_cloud_runtime::updates::request_exec(next);
        return Ok(());
    }
    let binding = IdentityBinding {
        workspace,
        api_url: authority.origin(),
        incarnation: args
            .storage_incarnation_id
            .ok_or_else(|| anyhow::anyhow!("storage_incarnation_required"))?,
        generation: args
            .generation
            .ok_or_else(|| anyhow::anyhow!("runtime_generation_required"))?,
    };
    let token = match args.boot_token_file {
        Some(path) => Some(std::fs::read_to_string(path)?.trim().to_owned()),
        None => std::env::var("ZUSE_RUNTIME_BOOT_TOKEN").ok(),
    };
    let mut phase = zuse_cloud_runtime::startup::Phase::new(&binding.workspace, "guest-identity");
    let mut identity = Identity::open(&directory, &binding, token.as_deref())?;
    phase.complete();
    drop(phase);
    let cancel = CancellationToken::new();
    let signal = cancel.clone();
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            if let Ok(mut term) =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            {
                tokio::select! {_=tokio::signal::ctrl_c()=>{},_=term.recv()=>{}}
                signal.cancel();
                return;
            }
        }
        let _ = tokio::signal::ctrl_c().await;
        signal.cancel();
    });
    let mut phase = zuse_cloud_runtime::startup::Phase::new(&binding.workspace, "guest-enrollment");
    let mut bootstrap = loop {
        match authority
            .enroll(&mut identity, &binding, token.as_deref())
            .await
        {
            Ok(boot) => break boot,
            Err(error) if supervisor::retryable(&error) => {
                #[cfg(unix)]
                zuse_cloud_runtime::updates::waiting_for_server(true);
                supervisor::wait(&cancel, 3).await;
                if cancel.is_cancelled() {
                    return Ok(());
                }
            }
            Err(error) => return Err(error),
        }
    };
    #[cfg(unix)]
    zuse_cloud_runtime::updates::waiting_for_server(false);
    phase.complete();
    drop(phase);
    let checkout = std::fs::canonicalize(
        args.workspace_root
            .ok_or_else(|| anyhow::anyhow!("workspace_root_required"))?,
    )?;
    ensure!(checkout.is_dir(), "workspace_checkout_missing");
    let profile = EngineProfile::hosted(
        &directory,
        &bootstrap.workspace_id,
        &bootstrap.zuse_account_id,
    )
    .with_durable_command_commits()
    .with_managed_recovery()
    .with_preparation_pending();
    let enrollment = match Storage::enrollment(&directory)? {
        Some(id) => id,
        None => authority.prepare_storage(&bootstrap).await?,
    };
    let mut storage = Storage::prepare(
        &directory,
        &profile.store_root().join("docs.sqlite3"),
        &bootstrap,
        &binding.incarnation,
        &enrollment,
    )?;
    // Before any agent can start: the account's instructions, skills and home
    // files. Fixed for this enrollment; a newer recipe arrives with the next
    // computer's bootstrap. Never fatal: the task runs without them. Only
    // after storage is prepared: a first start refuses unrecognized files in
    // the data directory, and this leaves a receipt there.
    apply_machine_delivery(&directory, &checkout, &bootstrap);
    let command_key = {
        let key = identity.open_transcript_key(&bootstrap.sealed_transcript_key)?;
        zuse_cloud_runtime::mailbox::CommandKey::parse(&key)?
    };
    zuse_cloud_runtime::mailbox::cold_recovery::quarantine_missing_ack(
        storage.database_path(),
        &bootstrap,
        &command_key,
        zuse_cloud_runtime::mailbox::process_start(&bootstrap),
    )?;
    let (credentials, updates) = tokio::sync::watch::channel(bootstrap.clone());
    let retained = storage.initialized();
    let interrupted_preparation = early_ingress::pending(&directory, &bootstrap, &enrollment)?;
    let repository_import_allowed = !retained || interrupted_preparation;
    if retained && interrupted_preparation && bootstrap.launch_intent.is_some() {
        // Fence delayed stage reports from the retired preparation process.
        // Its command/turn identity stays unchanged; only its bearer rotates.
        authority.renew(&mut identity).await?;
        bootstrap = identity
            .bootstrap()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
        credentials.send_replace(bootstrap.clone());
    }
    if bootstrap.extra.get("rustRepositoryCheckout").is_some()
        && !directory.join("rust-repository-ready.json").is_file()
    {
        ensure!(
            repository_import_allowed,
            "runtime_repository_import_required"
        );
    }
    early_ingress::begin(&directory, &bootstrap, &enrollment)?;
    let track_preparation =
        bootstrap.extra.get("rustFastStartVersion") == Some(&serde_json::json!(1));
    if track_preparation {
        zuse_cloud_runtime::workspace_wait::publish(&directory, &bootstrap, "pending")?;
    }
    let lock = InstanceLock::acquire(&directory)?;
    #[cfg(target_os = "linux")]
    zuse_providers::process::scope::retire_stale().await;
    let ipc = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, args.ipc_port)).await?;
    let choice = launch_choice(&bootstrap);
    let selected_agent = choice
        .as_ref()
        .map(|choice| agent_key(choice.agent))
        .or_else(|| {
            bootstrap
                .launch_intent
                .as_ref()
                .map(|intent| intent.agent.as_str())
        })
        .or_else(|| {
            bootstrap
                .extra
                .get("agent")
                .and_then(serde_json::Value::as_str)
        })
        .unwrap_or_else(|| {
            if bootstrap.extra.get("codexAuthMode") == Some(&serde_json::json!("broker-v1"))
                && bootstrap.extra.get("providerAuthMode") != Some(&serde_json::json!("broker-v1"))
            {
                "codex"
            } else {
                "claude"
            }
        });
    let native_execution = match &choice {
        // Native execution means subscription models run in Zuse's own
        // harness; credits use the managed transport, not hosted brokers.
        Some(choice) => {
            choice.harness() == HarnessId::Zuse
                && choice.payer != zuse_protocol::cloud_launch::Payer::Credits
        }
        None => legacy_native_execution(&bootstrap),
    };
    // Agent CLIs installed from harness bundles, adopted independently of
    // the image. Staged bundles still need a fresh offer before adoption.
    #[cfg(unix)]
    let harnesses = (!args.test_harness)
        .then(|| open_harnesses(&directory, &bootstrap, selected_agent))
        .flatten();
    #[cfg(unix)]
    let selected_executable = harnesses
        .as_ref()
        .and_then(|h| h.executable(provider_id(selected_agent)));
    #[cfg(not(unix))]
    let selected_executable = None;
    if !args.test_harness && !native_execution && selected_agent != "zuse" {
        agent_warmup::spawn(selected_agent, &directory, selected_executable);
    }
    let default_harness = if native_execution {
        HarnessId::Zuse
    } else if args.test_harness {
        HarnessId::Mock
    } else if selected_agent == "zuse" {
        HarnessId::Zuse
    } else if selected_agent == "codex" {
        HarnessId::Codex
    } else if selected_agent == "grok" {
        HarnessId::Grok
    } else if selected_agent == "antigravity" {
        HarnessId::Antigravity
    } else {
        HarnessId::ClaudeCode
    };
    let mut phase =
        zuse_cloud_runtime::startup::Phase::new(&binding.workspace, "guest-engine-assembly");
    let core = Arc::new(EngineCore::assemble_hosted(
        profile,
        Arc::new(zuse_engine::HarnessRegistry::new()),
        default_harness,
        lock,
        Some(bootstrap.chat_id.as_str()),
    )?);
    phase.complete();
    drop(phase);
    // Providers that do not keep memory restart this process on wake. Keep
    // remembering open chat terminals; they reopen once the workload
    // environment is attached (below).
    core.terminals
        .persist_to(directory.join("cloud-terminals.json"));
    if track_preparation {
        // The preparation check the note below asks for is this runtime's
        // own step: no chat asks about it, whatever its access level.
        core.sessions
            .set_runtime_commands(vec![zuse_cloud_runtime::workspace_wait::command(
                &directory, &bootstrap,
            )?])?;
        let data = directory.clone();
        let boot = bootstrap.clone();
        core.sessions
            .set_provider_context(Arc::new(move |request| {
                let context = (|| -> anyhow::Result<Option<String>> {
                    if zuse_cloud_runtime::workspace_wait::needs_wait(&data, &boot)? {
                        Ok(Some(zuse_cloud_runtime::workspace_wait::instruction(
                            &data, &boot,
                        )?))
                    } else {
                        Ok(None)
                    }
                })()
                .map_err(|error| zuse_engine::EngineError::Other(error.to_string()))?;
                if let Some(context) = context {
                    request.prompt.push_str(&context);
                }
                Ok(())
            }))?;
    }
    // Plugin calls use the renewable runtime credential, never a WorkOS session.
    core.plugins.set_runtime(Arc::new(
        zuse_cloud_runtime::plugins::RuntimePluginClient::new(authority.clone(), updates.clone()),
    ));
    // Cloud phones bill the computer's owner through the same runtime credential.
    core.use_runtime_phones(Arc::new(
        zuse_cloud_runtime::phones::RuntimePhoneGrants::new(authority.clone(), updates.clone()),
    ));
    core.sessions.set_cloud_computers();
    if bootstrap
        .extra
        .get(zuse_protocol::machine_setup::BOOTSTRAP_FLAG)
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        core.sessions.set_machine_setup();
    }
    core.sessions.set_ipc_port(ipc.local_addr()?.port());
    core.registry.set_secret_filter(secret_filter.clone());
    core.sessions.set_secret_filter(secret_filter.clone());
    core.doc_host.set_secret_filter(secret_filter.clone());
    core.doc_host.disable_native_provider_import();
    // A computer running one of an Intern's threads works on that Intern's
    // access policy from its first turn: the link is sealed into its launch.
    if let Some(link) = zuse_cloud_runtime::interns::thread_link(&bootstrap) {
        core.interns.work_for(link);
    }
    // The checkout is this computer's project, before any request can reach
    // the engine: an Intern made here works in it.
    if let Err(error) = zuse_cloud_runtime::interns::register_checkout(&core, &bootstrap, &checkout)
    {
        tracing::warn!(%error, "cloud project unavailable for this runtime start");
    }
    core.require_github_launcher();
    let canonical_task = bootstrap.extra.get("commandDeliveryMode")
        == Some(&serde_json::json!(zuse_protocol::cloud_task_commands::MODE))
        && bootstrap.extra.get("commandAdmissionVersion")
            == Some(&serde_json::json!(
                zuse_protocol::cloud_task_commands::VERSION
            ));
    if canonical_task {
        core.chat_runtime.require_canonical_commands();
    }
    let task_progress = if canonical_task {
        Some(zuse_cloud_runtime::task_progress::Publisher::open_with(
            storage.database_path(),
            &bootstrap,
            &core,
            zuse_cloud_runtime::mailbox::process_start(&bootstrap),
        )?)
    } else {
        None
    };
    if let Some(storage) = &bootstrap.runtime_storage {
        tokio::spawn(zuse_cloud_runtime::run_progress::report(
            core.sessions.watch_runs(),
            authority.clone(),
            updates.clone(),
            storage.storage_incarnation_id.clone(),
        ));
    }
    let publisher = if bootstrap.extra.get("nativeTranscriptProjectionEnabled")
        == Some(&serde_json::Value::Bool(true))
    {
        let key = identity.open_transcript_key(&bootstrap.sealed_transcript_key)?;
        Some(Arc::new(zuse_cloud_runtime::projection::Publisher::open(
            storage.database_path(),
            &key,
        )?))
    } else {
        None
    };
    let result = async {
        storage.commit()?;
        #[cfg(unix)]
        zuse_cloud_runtime::updates::locally_proven();
        authority.commit_storage(&bootstrap, &enrollment).await?;
        let rpc = if canonical_task {
            zuse_cloud_runtime::engine::CanonicalTaskRpc::new(core.rpc_service())
        } else {
            core.rpc_service()
        };
        let interns = core.interns.clone();
        // Names the Intern behind a publication's visibility change.
        let intern_names: zuse_cloud_runtime::publications::InternNames = Arc::new(move |chat: &str| {
            interns.list().ok()?.into_iter().find(|intern| {
                intern.coordinator_chat_id == chat || intern.workers.iter().any(|w| w.chat_id == chat)
            }).map(|intern| intern.config.name)
        });
        let rpc = zuse_cloud_runtime::publications::PublicationRpc::new(rpc, authority.clone(), updates.clone(), checkout.clone(), intern_names);
        let rpc = zuse_cloud_runtime::engine::PreparationRpc::new(rpc, core.chat_runtime.clone(), directory.clone());
        // Moving a chat to a device: export only, through signed links.
        // A chat moving in waits for the project's checkout: the
        // conversation is adopted below, long before the clone is in place.
        let (checkout_state, checkout_watch) = tokio::sync::watch::channel(zuse_cloud_runtime::engine::Checkout::Preparing);
        let rpc = zuse_cloud_runtime::engine::HandoffRpc::new(rpc, core.rpc_service(), authority.clone(), updates.clone(), checkout_watch);
        let ipc_task = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
            zuse_rpc::serve_ws_listener(ipc, rpc.clone()),
        ));
        // A reopened chat may wait for GitHub before it can run. Whoever has
        // it open must not read in the meantime that it is still archived.
        if zuse_cloud_runtime::saved_checkout::pending(directory.parent().unwrap_or(&directory)) {
            zuse_cloud_runtime::lifecycle::reopen(&core, &bootstrap)?;
        }
        // Only install conversation identity. No initial command, assets or
        // model handshake is admitted until project preparation completes.
        let adopted = adopt(&core, &bootstrap, &checkout, args.test_harness, &command_key, &authority, true).await;
        report_adoption(adopted, &authority, &updates, &cancel, &directory).await?;
        let ingress = if bootstrap.extra.get("preparationIngressVersion") == Some(&serde_json::json!(1)) {
            serde_json::json!({"diagnosticsReady":true,"agentReady":false,"credentialPreparationVersion":1})
        } else if !bootstrap.extra.contains_key("rustAllocationOperationId") {
            // A server without preparation ingress issues no allocation
            // operation; it has nothing to report preparation against.
            serde_json::json!({})
        } else { authority.preparation_ingress(&bootstrap).await? };
        let credential_reports = zuse_cloud_runtime::preparation::credential_reports_supported(&ingress);
        let selected_broker = if !args.test_harness && selected_agent != "zuse" && (
            bootstrap.extra.get("providerAuthMode") == Some(&serde_json::json!("broker-v1"))
            || bootstrap.extra.get("codexAuthMode") == Some(&serde_json::json!("broker-v1"))
        ) {
            let provider = match selected_agent {
                "claude" | "claude-code" => zuse_protocol::cloud_auth::CloudAuthProvider::Claude,
                "codex" => zuse_protocol::cloud_auth::CloudAuthProvider::Codex,
                "grok" => zuse_protocol::cloud_auth::CloudAuthProvider::Grok,
                "antigravity" => zuse_protocol::cloud_auth::CloudAuthProvider::Antigravity,
                _ => anyhow::bail!("runtime_agent_unsupported"),
            };
            let broker = zuse_cloud_runtime::grants::ProviderBroker::new(
                identity.grant_recipient(&bootstrap)?, provider, authority.clone(), updates.clone(),
            );
            broker.set_secret_filter(secret_filter.clone())?;
            Some((provider, broker))
        } else { None };
        let git_recipient = identity.git_recipient(&bootstrap)?;
        let workload_recipient = identity.workload_recipient(&bootstrap)?;
        // Zuse credits reach their model through the managed inference relay,
        // which needs nothing from the checkout either.
        let managed_credits = !args.test_harness
            && choice.as_ref().is_some_and(|choice| choice.payer == zuse_protocol::cloud_launch::Payer::Credits)
            && bootstrap.extra.get("rustManagedInferenceVersion") == Some(&serde_json::json!(1));
        let agent_access = if selected_broker.is_some() {
            zuse_cloud_runtime::preparation::AgentAccess::Account
        } else if managed_credits {
            zuse_cloud_runtime::preparation::AgentAccess::Credits
        } else {
            zuse_cloud_runtime::preparation::AgentAccess::Unbrokered
        };
        let fast_start = zuse_cloud_runtime::preparation::starts_alongside_checkout(
            canonical_task,
            bootstrap.launch_intent.is_some(),
            bootstrap.extra.get("rustFastStartVersion") == Some(&serde_json::json!(1)),
            agent_access,
            interrupted_preparation,
        );
        let early_workload = if fast_start {
            let workload = early_start::workload(&identity, &bootstrap, &authority, &updates)?;
            workload.set_secret_filter(secret_filter.clone())?;
            Some(workload)
        } else { None };
        let early_ready = Arc::new(tokio::sync::Notify::new());
        let mut early_brokers = Vec::new();
        if fast_start {
            for provider in [zuse_protocol::cloud_auth::CloudAuthProvider::Claude,
                zuse_protocol::cloud_auth::CloudAuthProvider::Codex,
                zuse_protocol::cloud_auth::CloudAuthProvider::Grok,
                zuse_protocol::cloud_auth::CloudAuthProvider::Antigravity] {
                let broker = zuse_cloud_runtime::preparation::reuse_selected(selected_broker.as_ref(), provider, || {
                    let broker = zuse_cloud_runtime::grants::ProviderBroker::new(
                        identity.grant_recipient(&bootstrap)?, provider, authority.clone(), updates.clone());
                    broker.set_secret_filter(secret_filter.clone())?;
                    Ok(broker)
                })?;
                early_brokers.push((provider, broker));
            }
        }
        if native_execution && fast_start {
            core.harness_models.install_hosted(Arc::new(zuse_cloud_runtime::grants::ProviderBrokers::new(
                early_brokers.iter().map(|(_, broker)| broker.clone()).collect(),
            ))).map_err(|_| anyhow::anyhow!("native_models_unavailable"))?;
        }
        let binding_wait_cancel = cancel.child_token();
        let preparation = async {
    let git_auth = if bootstrap
        .extra
        .get("gitAuthMode")
        .and_then(serde_json::Value::as_str)
        == Some("broker-v1")
    {
        let url = bootstrap
            .extra
            .get("rustRepositoryCheckout")
            .and_then(|v| v.get("repositoryUrl"))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("github_repository_missing"))?;
        let repository = zuse_cloud_runtime::github::repository_from_url(url)?;
        let auth = zuse_cloud_runtime::github::GithubAuth::start(
            git_recipient,
            authority.clone(),
            updates.clone(),
            &repository,
            &std::env::current_exe()?,
        )?;
        auth.set_secret_filter(secret_filter.clone())?;
        if bootstrap.extra.get("rustGithubCliVersion")==Some(&serde_json::json!(1)) {
            let launcher=auth.install_cli(&std::env::current_exe()?)?;
            core.install_github_launcher(launcher)?;
        }
        Some(auth)
    } else {
        None
    };
    // Bootstrap already prepared storage, which is all the Git grant requires.
    // Fetch it while the gateway commits storage; the repository step reuses
    // the cached grant. A failed prefetch is ignored and retried there.
    let storage_bound = zuse_cloud_runtime::preparation::wait_startup_binding(&bootstrap, updates.clone(), &binding_wait_cancel);
    match &git_auth {
        Some(auth) => {
            let prefetch = async {
                tokio::select! {
                    _ = binding_wait_cancel.cancelled() => {}
                    _ = auth.verify() => {}
                }
            };
            let (bound, ()) = tokio::join!(storage_bound, prefetch);
            bound?;
        }
        None => storage_bound.await?,
    }
    if let (Some(auth), Some(workload)) = (&git_auth, &early_workload) {
        if bootstrap.extra.get("rustGithubCliVersion") == Some(&serde_json::json!(1)) {
            workload.set_command_path(auth.cli_directory())?;
        }
    }
    let repository = async {
    // A reopened chat: its backup held only what GitHub doesn't have. Until
    // GitHub answers it says why it waits, and it goes on by itself.
    let home = directory.parent().unwrap_or(&directory).to_owned();
    let give_up = tokio::time::Instant::now() + PUT_BACK_LIMIT;
    while zuse_cloud_runtime::saved_checkout::pending(&home) {
        let put_back = async {
            if let Some(auth) = &git_auth { auth.verify().await?; }
            let helper = git_auth.as_ref().map(|auth| auth.helper_command().to_owned());
            let (home, checkout, cancel) = (home.clone(), checkout.clone(), cancel.clone());
            tokio::task::spawn_blocking(move || {
                zuse_cloud_runtime::repository::put_back_saved(&home, &checkout, helper.as_deref(), &cancel)
            }).await.map_err(|_| anyhow::anyhow!("repository_preparation_worker_failed"))?
        };
        let outcome = put_back.await;
        let report = match &outcome {
            Ok(()) => {
                let source = zuse_cloud_runtime::repository::prepared_source(
                    &directory, &binding.workspace, &binding.incarnation,
                )?;
                send_preparation(&authority, &updates, &cancel, &directory,
                    PreparationStage::Repository, PreparationStepState::Completed, Some(source), None).await
            }
            Err(error) => {
                let detail = repository_failure_detail(&updates, error);
                send_preparation(&authority, &updates, &cancel, &directory,
                    PreparationStage::Repository, PreparationStepState::Failed, None, detail).await
            }
        };
        if let Err(refused) = report {
            tracing::warn!(error = %refused, "A reopened chat's checkout could not be reported");
        }
        let Err(error) = outcome else { break };
        // Its text is a code; what Git printed was logged with it.
        tracing::warn!(error = %error, "A reopened chat's files did not come back from GitHub");
        ensure!(tokio::time::Instant::now() < give_up, error);
        tokio::select! {
            _ = cancel.cancelled() => anyhow::bail!("runtime_preparation_cancelled"),
            _ = tokio::time::sleep(PUT_BACK_RETRY) => {}
        }
    }
    // A restart (Restart, a retained wake) of a computer whose checkout
    // already finished has nothing to prepare: re-verifying GitHub there
    // only lets a refused grant fail a healthy computer.
    let mut already_prepared = false;
    if let Some(plan) = bootstrap.extra.get("rustRepositoryCheckout") {
        ensure!(
            repository_import_allowed || directory.join("rust-repository-ready.json").is_file(),
            "runtime_repository_import_required"
        );
        let plan: zuse_cloud_runtime::repository::CheckoutPlan =
            serde_json::from_value(plan.clone())?;
        already_prepared = zuse_cloud_runtime::repository::already_prepared(
            &directory, &checkout, &binding.workspace, &binding.incarnation, &plan,
        );
        if already_prepared {
            // Idempotent; a no-op without an initial task (retained starts).
            let source = zuse_cloud_runtime::repository::prepared_source(
                &directory, &binding.workspace, &binding.incarnation,
            )?;
            report_preparation(&authority, &updates, &cancel, &directory,
                PreparationStage::Repository, PreparationStepState::Completed, Some(source)).await?;
        }
    }
    if let Some(plan) = bootstrap.extra.get("rustRepositoryCheckout").filter(|_| !already_prepared) {
        let plan: zuse_cloud_runtime::repository::CheckoutPlan =
            serde_json::from_value(plan.clone())?;
        let repository_progress = report_preparation(
            &authority,
            &updates,
            &cancel,
            &directory,
            PreparationStage::Repository,
            PreparationStepState::Running,
            None,
        );
        if let Some(auth) = &git_auth {
            let access = zuse_cloud_runtime::preparation::access_with_progress(
                repository_progress, auth.verify(),
            ).await?;
            if let Err(error) = access {
                report_preparation(
                    &authority,
                    &updates,
                    &cancel,
                    &directory,
                    PreparationStage::Repository,
                    PreparationStepState::Failed,
                    None,
                )
                .await?;
                return Err(error);
            }
        } else {
            repository_progress.await?;
        }
        let prepared = {
            let directory = directory.clone();
            let checkout = checkout.clone();
            let workspace = binding.workspace.clone();
            let incarnation = binding.incarnation.clone();
            let helper = git_auth.as_ref().map(|auth| auth.helper_command().to_owned());
            let repository_cancel = cancel.clone();
            tokio::task::spawn_blocking(move || {
                zuse_cloud_runtime::repository::prepare_cancellable(
                    &directory, &checkout, &workspace, &incarnation, &plan,
                    helper.as_deref(), &repository_cancel,
                )
            }).await.map_err(|_| anyhow::anyhow!("repository_preparation_worker_failed"))?
        };
        match prepared {
            Ok(()) => {
                let source = zuse_cloud_runtime::repository::prepared_source(
                    &directory,
                    &binding.workspace,
                    &binding.incarnation,
                )?;
                report_preparation(
                    &authority,
                    &updates,
                    &cancel,
                    &directory,
                    PreparationStage::Repository,
                    PreparationStepState::Completed,
                    Some(source),
                )
                .await?;
            }
            Err(error) => {
                report_repository_failure(&authority, &updates, &cancel, &directory, &error)
                    .await?;
                return Err(error);
            }
        }
    }
    if let Some(auth) = &git_auth {
        let settings = auth.checkout_settings(&checkout);
        match settings.apply().await {
            Ok(engine) => engine.set(&core.repos),
            // Configured on its first start; git asks the helper for a fresh
            // grant on use, so a refused grant now must not stop the computer.
            // Only a fixed code: grant errors may carry URLs or bodies.
            Err(_) if already_prepared => tracing::warn!(
                code = "github_checkout_configure_deferred",
                "Could not refresh the prepared checkout's Git sign-in; keeping the existing one"
            ),
            Err(error) => return Err(error),
        }
        tokio::spawn(zuse_cloud_runtime::github::follow_settings(
            settings,
            core.repos.clone(),
            core.sessions.watch_sessions(),
            cancel.clone(),
        ));
    }
        Ok(())
    };
    let repository = async {
        let outcome = repository.await;
        checkout_state.send_replace(match &outcome {
            Ok(()) => zuse_cloud_runtime::engine::Checkout::Ready,
            Err(error) => zuse_cloud_runtime::engine::Checkout::Failed(error.to_string()),
        });
        outcome
    };
    let credentials = async {
        // Retained resumes keep their lazy grants/processes; only fresh task
        // preparation performs this selected-agent access prefetch.
        if bootstrap.launch_intent.is_none() { return Ok(()); }
        if let Some((_, broker)) = &selected_broker {
            let access = async {
                tokio::select! {
                    _ = cancel.cancelled() => anyhow::bail!("runtime_preparation_cancelled"),
                    outcome = broker.credential() => outcome.map(|_| ()),
                }
            };
            let outcome = if credential_reports {
                zuse_cloud_runtime::preparation::access_with_progress(
                    report_preparation(&authority, &updates, &cancel, &directory,
                        PreparationStage::Credentials, PreparationStepState::Running, None),
                    access,
                ).await?
            } else {
                access.await
            };
            if credential_reports {
                report_preparation(&authority, &updates, &cancel, &directory,
                    PreparationStage::Credentials,
                    if outcome.is_ok() { PreparationStepState::Completed } else { PreparationStepState::Failed },
                    None).await?;
            }
            // Never expose authority/vendor error bodies or credential material.
            outcome.map_err(|_| anyhow::anyhow!("credential_preparation_failed"))?;
        }
        if let Some(workload) = &early_workload {
            for (provider, broker) in &early_brokers {
                if selected_broker.as_ref().is_some_and(|(selected, _)| selected == provider)
                    || bootstrap.extra.get("managedAgentCatalogs").and_then(|catalogs| catalogs.get(provider.id())).is_some() {
                    #[cfg(unix)]
                    let source = harness_source(harnesses.as_ref(), provider.id());
                    #[cfg(not(unix))]
                    let source = None;
                    early_start::install(&core, &bootstrap, &directory, *provider, broker.clone(), workload.clone(), source)?;
                }
            }
            if agent_access == zuse_cloud_runtime::preparation::AgentAccess::Credits {
                core.harness_models.set_hosted_managed_inference(
                    bootstrap.workspace_id.clone(),
                    zuse_cloud_runtime::inference_relay::start(bootstrap.workspace_id.clone(), cancel.clone()).await?,
                    workload.clone(),
                    cancel.clone(),
                )?;
            }
            if let Some(progress) = &task_progress { progress.confirm_carried(&authority, &updates, &cancel).await?; }
            core.chat_runtime.complete_preparation(core.chat_runtime.preparation_epoch())?;
            let intent = bootstrap.launch_intent.as_ref().expect("fast start requires initial intent");
            let current = updates.borrow().clone();
            authority.early_agent_ready(&current, &intent.command_id).await?;
            early_ready.notify_one();
            core.chat_runtime.kick();
        }
        Ok(())
    };
    zuse_cloud_runtime::preparation::join_repository_and_credentials(repository, credentials).await?;
    ensure!(!cancel.is_cancelled(), "runtime_preparation_cancelled");
    let configured_environment = bootstrap
        .extra
        .get("environmentRecipe")
        .map(|recipe| {
            serde_json::from_value::<zuse_protocol::cloud_computers::EnvironmentRecipe>(
                recipe.clone(),
            )
        })
        .transpose()?;
    let mut workload_bindings = bootstrap
        .extra
        .get("workloadSecretBindings")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if let Some(recipe) = &configured_environment {
        workload_bindings.extend(
            zuse_cloud_runtime::environment::selected_recipe(&checkout, recipe)?.secret_bindings,
        );
    }
    workload_bindings.sort();
    workload_bindings.dedup();
    if fast_start {
        // An already-running native process cannot receive new environment
        // variables. Reject undeclared repository bindings before tools proceed.
        let mut declared = bootstrap.extra.get("workloadSecretBindings").and_then(serde_json::Value::as_array)
            .into_iter().flatten().filter_map(serde_json::Value::as_str).map(str::to_owned).collect::<Vec<_>>();
        if let Some(recipe) = &configured_environment { declared.extend(recipe.secret_bindings.clone()); }
        if !workload_bindings.iter().all(|binding| declared.contains(binding)) {
            report_preparation(&authority, &updates, &cancel, &directory,
                PreparationStage::Environment, PreparationStepState::Failed, None).await?;
            anyhow::bail!("early_agent_requires_declared_secret_bindings");
        }
    }
    let workload = zuse_cloud_runtime::workload_secrets::Broker::from_recipient(
        workload_recipient,
        &bootstrap,
        authority.clone(),
        updates.clone(),
        workload_bindings,
    )?;
    workload.set_secret_filter(secret_filter.clone())?;
    // A credit model that started alongside the checkout already has it.
    if !args.test_harness && !(fast_start && agent_access == zuse_cloud_runtime::preparation::AgentAccess::Credits)
        && bootstrap.extra.get("rustManagedInferenceVersion") == Some(&serde_json::json!(1)) {
        core.harness_models.set_hosted_managed_inference(
            bootstrap.workspace_id.clone(), zuse_cloud_runtime::inference_relay::start(bootstrap.workspace_id.clone(), cancel.clone()).await?, workload.clone(), cancel.clone(),
        )?;
    }
    if bootstrap.extra.get("rustGithubCliVersion")==Some(&serde_json::json!(1)) {
        if let Some(auth)=&git_auth {workload.set_command_path(auth.cli_directory())?;}
    }
    let workload_values = workload.values(false).await?;
    let _environment_services = if let Some(recipe) = bootstrap.extra.get("environmentRecipe") {
        report_preparation(
            &authority,
            &updates,
            &cancel,
            &directory,
            PreparationStage::Environment,
            PreparationStepState::Running,
            None,
        )
        .await?;
        let result: Result<_> = async {
            let recipe: zuse_protocol::cloud_computers::EnvironmentRecipe =
                serde_json::from_value(recipe.clone())?;
            if let Some(cache)=bootstrap.extra.get("rustProjectCache") {
                zuse_cloud_runtime::project_cache::consume(
                    std::path::Path::new(zuse_cloud_runtime::project_cache::ROOT),
                    &directory,&checkout,&binding.workspace,&binding.incarnation,cache,&recipe,
                )?;
            }
            let prepared = zuse_cloud_runtime::environment::prepare_with_protection(
                &directory,
                &checkout,
                &binding.workspace,
                &binding.incarnation,
                &recipe,
                &workload_values,
                zuse_cloud_runtime::environment::OutputProtection::new(secret_filter.clone()),
            )
            .await?;
            #[cfg(target_os = "linux")]
            {
                Ok(Some(
                    zuse_cloud_runtime::environment::start_services_with_protection(
                        &directory,
                        &prepared,
                        workload_values.clone(),
                        zuse_cloud_runtime::environment::OutputProtection::new(
                            secret_filter.clone(),
                        ),
                    )
                    .await?,
                ))
            }
            #[cfg(not(target_os = "linux"))]
            {
                ensure!(
                    prepared.recipe.startup.is_empty(),
                    "environment_startup_requires_linux"
                );
                Ok(Some(()))
            }
        }
        .await;
        match result {
            Ok(services) => {
                report_preparation(
                    &authority,
                    &updates,
                    &cancel,
                    &directory,
                    PreparationStage::Environment,
                    PreparationStepState::Completed,
                    None,
                )
                .await?;
                services
            }
            Err(error) => {
                report_preparation(
                    &authority,
                    &updates,
                    &cancel,
                    &directory,
                    PreparationStage::Environment,
                    PreparationStepState::Failed,
                    None,
                )
                .await?;
                return Err(error);
            }
        }
    } else {
        None
    };
            Ok::<_, anyhow::Error>((git_auth, workload, _environment_services))
        };
        tokio::pin!(preparation);
        let cycle = cancel.child_token();
        let stop_task = if fast_start {
            let (_, mut events) = core.sessions.subscribe(&bootstrap.initial_session_id, 0)?;
            let (cancel, cycle, data, boot) = (cancel.clone(), cycle.clone(), directory.clone(), bootstrap.clone());
            Some(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                let mut first_output = true;
                loop {
                    tokio::select! {
                        _ = cycle.cancelled() => break,
                        event = events.recv() => match event {
                            Ok(event) if matches!(event.event, zuse_protocol::AgentEvent::Done { status: zuse_protocol::DoneStatus::Interrupted, .. }) => {
                                let _ = zuse_cloud_runtime::workspace_wait::publish(&data, &boot, "cancelled");
                                cancel.cancel(); break;
                            }
                            Ok(event) if first_output && matches!(event.event, zuse_protocol::AgentEvent::TextDelta { .. } | zuse_protocol::AgentEvent::ReasoningDelta { .. }) => {
                                first_output = false;
                                tracing::info!(workspace=%boot.workspace_id, phase="first-model-output", observed_at=zuse_cloud_runtime::now_ms(), "Cloud startup milestone");
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            _ => {},
                        }
                    }
                }
            })))
        } else { None };
        let preparing_mailbox = if fast_start {
            active::mailbox(&core, &authority, &identity, &bootstrap, storage.database_path(),
                &checkout, args.test_harness, &updates, task_progress.as_ref(),
                Some(&zuse_cloud_runtime::grants::ProviderBrokers::new(
                    early_brokers.iter().map(|(_, broker)| broker.clone()).collect(),
                )))?
        } else { None };
        let mailbox_task = preparing_mailbox.map(|mailbox| {
            let authority = authority.clone(); let updates = updates.clone(); let cancel = cycle.clone();
            let ready = early_ready.clone(); let fatal = cancel.clone();
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                tokio::select! { _ = ready.notified() => {}, _ = cancel.cancelled() => return Ok(()) }
                let result = mailbox.run(authority, updates, cancel).await;
                if result.is_err() { fatal.cancel(); }
                result
            }))
        });
        let progress_task = if fast_start {
            task_progress.as_ref().map(|progress| {
                let progress = progress.clone(); let authority = authority.clone(); let updates = updates.clone(); let cancel = cycle.clone();
                tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                    let boot = updates.borrow().clone();
                    let binding = zuse_cloud_runtime::preparation::wait_startup_binding(&boot, updates.clone(), &cancel).await;
                    if cancel.is_cancelled() { return Ok(()); }
                    binding?;
                    progress.run(authority, updates, cancel).await
                }))
            })
        } else { None };
        let projection_task = if fast_start {
            publisher.as_ref().map(|publisher| {
                let publisher = publisher.clone(); let core = core.clone();
                let authority = authority.clone(); let updates = updates.clone(); let cancel = cycle.clone();
                tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                    let boot = updates.borrow().clone();
                    if zuse_cloud_runtime::preparation::wait_startup_binding(&boot, updates.clone(), &cancel).await.is_err() { return; }
                    publisher.run(core, authority, updates, cancel).await
                }))
            })
        } else { None };
        // Preparation done parks the gateway socket instead of closing it:
        // the serving supervisor below carries it on, so a first turn whose
        // model stream is relayed over it never sees a reconnect (INF-12).
        let park = CancellationToken::new();
        let (prepared, carried) = {
            let gateway = supervisor::serve(&authority, &mut identity, rpc.clone(), cycle.clone(), Some(park.clone()), credentials.clone(), None);
            tokio::pin!(gateway);
            tokio::select! {
                result = &mut preparation => {
                    match result {
                        Ok(value) => {
                            if track_preparation { zuse_cloud_runtime::workspace_wait::publish(&directory, &bootstrap, if cancel.is_cancelled() { "cancelled" } else { "ready" })?; }
                            park.cancel();
                            cycle.cancel();
                            let carried = gateway.await?;
                            (value, carried)
                        }
                        Err(error) => {
                            // Failed before the repository step finished: a chat
                            // moving in hears why instead of waiting.
                            checkout_state.send_if_modified(|state| {
                                let preparing = *state == zuse_cloud_runtime::engine::Checkout::Preparing;
                                if preparing { *state = zuse_cloud_runtime::engine::Checkout::Failed(error.to_string()); }
                                preparing
                            });
                            if track_preparation { zuse_cloud_runtime::workspace_wait::publish(&directory, &bootstrap, if cancel.is_cancelled() { "cancelled" } else { "failed" })?; }
                            // Retain the same engine and diagnostic terminals.
                            // The failed stage remains visible; no retry can
                            // resend its durable first message implicitly.
                            tracing::warn!(error = %error, "Cloud preparation requires attention; diagnostic gateway retained");
                            let _ = gateway.await;
                            return Err(error);
                        }
                    }
                }
                result = &mut gateway => {
                    binding_wait_cancel.cancel();
                    cycle.cancel();
                    // Blocking checkout work may still own its child process.
                    // Join preparation before acknowledging quiescence so no
                    // Git/setup writer can survive a parked receipt.
                    let _ = (&mut preparation).await;
                    result?;
                    anyhow::bail!("runtime_preparation_gateway_stopped");
                }
            }
        };
        cycle.cancel();
        if let Some(task) = mailbox_task { task.await??; }
        if let Some(task) = progress_task { task.await??; }
        if let Some(task) = projection_task { let _ = task.await; }
        if let Some(task) = stop_task { task.await?; }
        let (_git_auth, workload, _environment_services) = prepared;
    let mut resume_brokers = None;
    let registry = if args.test_harness {
        ensure!(
            bootstrap
                .launch_intent
                .as_ref()
                .is_none_or(|i| i.agent == "mock"),
            "runtime_test_harness_mismatch"
        );
        let registry = zuse_engine::HarnessRegistry::new();
        registry.register(Arc::new(zuse_providers::mock::MockHarness {
            script: vec![
                zuse_protocol::AgentEvent::TextDelta {
                    text: "Cloud runtime fixture reply".into(),
                },
                zuse_protocol::AgentEvent::Done {
                    status: zuse_protocol::DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: None,
                },
            ],
        }));
        registry
    } else if bootstrap.extra.get("providerAuthMode") == Some(&serde_json::json!("broker-v1"))
        || bootstrap.extra.get("codexAuthMode") == Some(&serde_json::json!("broker-v1"))
    {
        let registry = zuse_engine::HarnessRegistry::new();
        ensure!(matches!(selected_agent, "claude" | "claude-code" | "codex" | "grok" | "antigravity" | "zuse"), "runtime_agent_unsupported");
        let managed_catalogs: std::collections::BTreeMap<String, zuse_protocol::cloud_catalog::CloudAgentModels> = bootstrap.extra.get("managedAgentCatalogs")
            .map(|value| serde_json::from_value(value.clone())).transpose()?.unwrap_or_default();
        let mut brokers = Vec::new();
        for provider in [
            zuse_protocol::cloud_auth::CloudAuthProvider::Claude,
            zuse_protocol::cloud_auth::CloudAuthProvider::Codex,
            zuse_protocol::cloud_auth::CloudAuthProvider::Grok,
            zuse_protocol::cloud_auth::CloudAuthProvider::Antigravity,
        ] {
        let broker = zuse_cloud_runtime::preparation::reuse_selected(
            early_brokers.iter().find(|(id, _)| *id == provider).or(selected_broker.as_ref()), provider, || {
                let broker = zuse_cloud_runtime::grants::ProviderBroker::new(
                    identity.grant_recipient(&bootstrap)?, provider, authority.clone(), updates.clone(),
                );
                broker.set_secret_filter(secret_filter.clone())?;
                Ok(broker)
            },
        )?;
        brokers.push(broker.clone());
        if !managed_catalogs.is_empty() && !managed_catalogs.contains_key(provider.id()) {
            continue;
        }
        if managed_catalogs.is_empty() && provider.id() != if selected_agent == "claude-code" { "claude" } else { selected_agent } {
            continue;
        }

        #[cfg(unix)]
        let source = harness_source(harnesses.as_ref(), provider.id());
        #[cfg(not(unix))]
        let source: Option<zuse_providers::ExecutableSource> = None;
        match provider {
            zuse_protocol::cloud_auth::CloudAuthProvider::Claude => registry.register(Arc::new({
                let harness = zuse_providers::ClaudeHarness::new().with_credentials(
                    zuse_cloud_runtime::workload_secrets::Credentials::wrap(
                        broker,
                        workload.clone(),
                    ),
                );
                match source {
                    Some(source) => harness.with_executable_source(source),
                    None => harness,
                }
            })),
            zuse_protocol::cloud_auth::CloudAuthProvider::Codex => registry.register(Arc::new({
                let harness = zuse_providers::CodexHarness::new()
                    .with_managed_startup()
                    .with_managed_memory_sessions(
                        (bootstrap.extra.get("internalCodexMemoryTransportReset")
                            == Some(&serde_json::json!(true)))
                        .then(|| broker.native_memory_sessions()),
                    )
                    .with_internal_tool_observations(
                        bootstrap.extra.get("internalCodexToolObservations")
                            == Some(&serde_json::json!(true)),
                    )
                    .with_credentials(
                        zuse_cloud_runtime::workload_secrets::CodexCredentials::wrap(
                            broker,
                            workload.clone(),
                        ),
                    );
                match source {
                    Some(source) => harness.with_executable_source(source),
                    None => harness,
                }
            })),
            #[cfg(unix)]
            zuse_protocol::cloud_auth::CloudAuthProvider::Grok => {
                let helper = std::env::var_os("ZUSE_GROK_AUTH_HELPER")
                    .map(PathBuf::from)
                    .unwrap_or(std::env::current_exe()?.with_file_name("zuse-grok-auth"));
                let sessions = directory.join("grok-managed").join("sessions");
                let credentials = zuse_cloud_runtime::grok_auth::LazyGrokAuth::new(
                    broker,
                    helper,
                    directory.join("grok-managed"),
                );
                let harness = zuse_providers::AcpHarness::grok()
                    .with_sessions_root(sessions)
                    .with_credentials(zuse_cloud_runtime::workload_secrets::Credentials::wrap(
                        credentials,
                        workload.clone(),
                    ));
                registry.register(Arc::new(match source {
                    Some(source) => harness.with_executable_source(source),
                    None => harness,
                }));
            }
            #[cfg(unix)]
            zuse_protocol::cloud_auth::CloudAuthProvider::Antigravity => {
                let harness = zuse_cloud_runtime::antigravity_auth::harness(
                    broker,
                    &directory,
                    workload.clone(),
                )?;
                registry.register(Arc::new(match source {
                    Some(source) => harness.with_executable_source(source),
                    None => harness,
                }));
            }
            _ => anyhow::bail!("runtime_agent_unsupported"),
        }
        }
        let brokers = zuse_cloud_runtime::grants::ProviderBrokers::new(brokers);
        if native_execution && !fast_start {
            core.harness_models.install_hosted(Arc::new(brokers.clone()))
                .map_err(|_| anyhow::anyhow!("native_models_unavailable"))?;
        }
        if bootstrap.zuse_account_id.starts_with("organization:") {
            brokers.bind_usage_resume(&core);
        }
        resume_brokers = Some(brokers);
        registry
    } else {
        default_registry()
    };
    for descriptor in registry.descriptors() {
        if let Ok(harness) = registry.resolve(descriptor.id) {
            core.registry.register(harness);
        }
    }

        // Selected harnesses discover current models with their brokered account.
        workload.attach_terminals(core.terminals.clone()).await?;
        // Reopen the chat terminals that were open before a restart (fresh
        // shells, same ids, a restart notice). After the workload environment
        // so restored shells get its bindings and command path.
        let reopened = core.terminals.restore();
        if reopened > 0 {
            tracing::info!(reopened, "Reopened terminals after a restart");
        }
        let resume = if bootstrap.launch_intent.is_none() {
            let directive = authority
                .lifecycle(
                    &bootstrap,
                    zuse_protocol::cloud_lifecycle::RuntimeRequest::Query,
                )
                .await?;
            if let Some(d) = &directive {
                zuse_cloud_runtime::lifecycle::activate(&core, &bootstrap, d)?;
            }
            directive
        } else {
            None
        };
        let prepared_bootstrap = updates.borrow().clone();
        let adopted = adopt(
            &core,
            &prepared_bootstrap,
            &checkout,
            args.test_harness,
            &command_key,
            &authority,
            false,
        )
        .await;
        report_adoption(adopted, &authority, &updates, &cancel, &directory).await?;
        if !core.chat_runtime.preparation_ready() && let Some(progress) = &task_progress { progress.confirm_carried(&authority, &updates, &cancel).await?; }
        if !core.chat_runtime.preparation_ready() { core.chat_runtime.complete_preparation(core.chat_runtime.preparation_epoch())?; }
        core.chat_runtime.kick();
        early_ingress::complete(&directory, &bootstrap, &enrollment)?;
        if let Some(intent) = &bootstrap.launch_intent {
            let head = core
                .sessions
                .subscribe(&bootstrap.initial_session_id, 0)?
                .0
                .last()
                .map(|e| e.seq as i64)
                .unwrap_or(0);
            loop {
                match authority
                    .launch_ready(
                        identity
                            .bootstrap()
                            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?,
                        &intent.command_id,
                        head,
                    )
                    .await
                {
                    Ok(()) => {
                        identity.complete_launch(&intent.command_id)?;
                        break;
                    }
                    Err(error) if supervisor::retryable(&error) => {
                        supervisor::wait(&cancel, 3).await;
                        if cancel.is_cancelled() {
                            return Ok(());
                        }
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        if let Some(d) = resume {
            authority
                .lifecycle(
                    &bootstrap,
                    zuse_protocol::cloud_lifecycle::RuntimeRequest::Resumed {
                        operation_id: d.operation_id,
                        // This process started fresh: memory was not kept.
                        wake: Some(zuse_protocol::cloud_lifecycle::Wake { from_memory: false }),
                    },
                )
                .await?;
        }
        tracing::info!("Cloud runtime enrolled; serving workspace gateway");
        credentials.send_replace(
            identity
                .bootstrap()
                .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?
                .clone(),
        );
        // Automations are optional: a failed attach leaves them off for this
        // run instead of ending startup before the health signal.
        let automations = bootstrap.extra.get("automationsEnabled")
            == Some(&serde_json::Value::Bool(true))
            && match zuse_cloud_runtime::automations::attach_project(&core, &bootstrap, &checkout)
            {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(%error, "automations unavailable for this runtime start");
                    false
                }
            };
        let _automation_task =
            if automations {
                let core = core.clone();
                let authority = authority.clone();
                let updates = updates.clone();
                let cancel = cancel.clone();
                Some(tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
                    async move {
                        zuse_cloud_runtime::automations::run(core, authority, updates, cancel).await
                    },
                )))
            } else {
                None
            };
        core.interns
            .set_slack(Arc::new(zuse_cloud_runtime::interns::ChannelSlack::new(
                authority.clone(),
                updates.clone(),
            )));
        core.interns
            .set_discord(Arc::new(zuse_cloud_runtime::interns::ChannelDiscord::new(
                authority.clone(),
                updates.clone(),
            )));
        // Intern files live on the scope Drive when the server offers it;
        // files from before move there once.
        // Servers send the pre-rename key; accept either.
        if ["zapperFilesOnDrive", "internFilesOnDrive"]
            .iter()
            .any(|key| updates.borrow().extra.get(*key) == Some(&serde_json::json!(true)))
        {
            let drive: Arc<dyn zuse_engine::interns::RemoteFiles> = Arc::new(
                zuse_cloud_runtime::interns::DriveFiles::new(authority.clone(), updates.clone()),
            );
            let core = core.clone();
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || {
                let mut retry = std::time::Duration::from_secs(1);
                loop {
                    if cancel.is_cancelled() { return; }
                    match core.interns.use_remote_files(drive.clone()) {
                        Ok(moved) => {
                            if moved > 0 {
                                tracing::info!(moved, "Intern files moved to Drive");
                            }
                            return;
                        }
                        Err(error) => {
                            tracing::warn!(%error, "Intern file move to Drive deferred");
                            let deadline = std::time::Instant::now() + retry;
                            while std::time::Instant::now() < deadline {
                                if cancel.is_cancelled() { return; }
                                std::thread::sleep(std::time::Duration::from_millis(100).min(deadline.saturating_duration_since(std::time::Instant::now())));
                            }
                            retry = (retry * 2).min(std::time::Duration::from_secs(60));
                        }
                    }
                }
            });
        }
        // Servers send the pre-rename key; accept either.
        if ["zapperThreads", "internThreads"]
            .iter()
            .any(|key| updates.borrow().extra.get(*key) == Some(&serde_json::json!(true)))
        {
            core.interns
                .set_remote_threads(Arc::new(zuse_cloud_runtime::interns::OrchestrationThreads::new(
                    authority.clone(),
                    updates.clone(),
                )));
        } else {
            core.interns.keep_threads_here();
        }
        let _thread_sessions = {
            let core = core.clone();
            let authority = authority.clone();
            let updates = updates.clone();
            let cancel = cancel.clone();
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                zuse_cloud_runtime::interns::run(core, authority, updates, cancel).await
            }))
        };
        // An Intern computer creates the Intern its launch carries.
        let launched_intern = {
            let launch = updates.borrow();
            launch
                .extra
                .get(zuse_protocol::interns::LAUNCH_KEY)
                .or_else(|| launch.extra.get(zuse_protocol::interns::legacy::LAUNCH_KEY))
                .filter(|command| command.is_object())
                .cloned()
        };
        let _launched_intern = launched_intern.map(|command| {
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
                zuse_cloud_runtime::interns::keep_creating_launched(
                    core.clone(),
                    command,
                    cancel.clone(),
                ),
            ))
        });
        // Interns made before their checkout was registered get it now. It
        // may read the Drive, so it never holds up startup.
        let _linked_checkout = {
            let core = core.clone();
            tokio_util::task::AbortOnDropHandle::new(tokio::spawn(async move {
                match zuse_cloud_runtime::interns::link_checkout(&core).await {
                    Ok(0) => {}
                    Ok(linked) => tracing::info!(linked, "Interns linked to this computer's checkout"),
                    Err(error) => tracing::warn!(%error, "Intern checkout link deferred"),
                }
            }))
        };
        // Enrolled, storage committed, engine adopted: an updated runtime in
        // probation is now healthy and keeps the new binary.
        #[cfg(unix)]
        zuse_cloud_runtime::updates::startup_healthy();
        #[cfg(unix)]
        authority.enable_combined_updates(harnesses.as_ref().map(|h| h.poll()));
        #[cfg(unix)]
        let _harness_updates = harnesses.as_ref().and_then(|harnesses| {
            active::harness_updates(
                harnesses,
                &core,
                storage.database_path(),
                &authority,
                &updates,
                &cancel,
            )
        });
        let runtime_updates = active::RuntimeUpdates::start(
            &directory,
            &core,
            storage.database_path(),
            &authority,
            &updates,
            &cancel,
        )
        .await;
        let previews = bootstrap.extra.get("cloudPreviewsEnabled") == Some(&serde_json::Value::Bool(true));
        let preview_stop = cancel.child_token();
        let preview_task = if previews {
            let roots = vec![checkout.clone()];
            core.previews.start(Arc::new(move || roots.clone()), None).await;
            Some(tokio::spawn(zuse_cloud_runtime::previews::run(
                core.previews.clone(), authority.clone(), updates.clone(),
                directory.clone(), checkout.clone(), preview_stop.clone(),
            )))
        } else { None };
        let result = active::run(
            &core,
            &authority,
            &mut identity,
            rpc,
            publisher.as_ref(),
            &directory,
            storage.database_path(),
            &checkout,
            args.test_harness,
            &cancel,
            &credentials,
            &updates,
            resume_brokers.as_ref(),
            &workload,
            task_progress.as_ref(),
            runtime_updates.as_ref(),
            previews,
            carried,
        )
        .await;
        preview_stop.cancel();
        if let Some(task) = preview_task { let _ = task.await; }
        drop(runtime_updates);
        drop(ipc_task);
        result
    }
    .await;
    cancel.cancel();
    let current = identity.bootstrap().cloned().unwrap_or(bootstrap);
    let shutdown = match authority
        .lifecycle(
            &current,
            zuse_protocol::cloud_lifecycle::RuntimeRequest::Query,
        )
        .await
    {
        Ok(Some(d))
            if matches!(
                d.action,
                zuse_protocol::cloud_lifecycle::Action::Pause
                    | zuse_protocol::cloud_lifecycle::Action::Archive
            ) && d.phase == "quiescing" =>
        {
            Some(zuse_cloud_runtime::lifecycle::hold(&core, &current, d))
        }
        _ => None,
    };
    core.shutdown().await;
    if let Some(progress) = &task_progress {
        tokio::time::timeout(
            std::time::Duration::from_secs(8),
            progress.flush(&authority, &current),
        )
        .await
        .map_err(|_| anyhow::anyhow!("task_progress_flush_timeout"))??;
    }
    if let Some(shutdown) = shutdown {
        shutdown?
            .acknowledge(&core, &authority, &current, publisher.as_deref())
            .await?;
        return Ok(());
    }
    result
}
/// A conversation the runtime cannot adopt fails the agent step, so the chat
/// shows why instead of sitting in setup after this process exits. The report
/// is best effort: a server that predates the agent step refuses it.
async fn report_adoption(
    adopted: Result<()>,
    authority: &Authority,
    updates: &tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    cancel: &CancellationToken,
    data: &std::path::Path,
) -> Result<()> {
    if let Err(error) = &adopted {
        tracing::warn!(%error, "Cloud conversation adoption failed");
        let failed = PreparationStepState::Failed;
        if let Err(report) = report_preparation(
            authority,
            updates,
            cancel,
            data,
            PreparationStage::Agent,
            failed,
            None,
        )
        .await
        {
            tracing::warn!(error = %report, "Agent startup failure was not reported");
        }
    }
    adopted
}
/// Stage reports are durable and idempotent, and cannot admit a turn. Retained
/// resume skips initial preparation reporting and keeps the original source pin.
async fn report_preparation(
    authority: &Authority,
    updates: &tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    cancel: &CancellationToken,
    data: &std::path::Path,
    stage: PreparationStage,
    state: PreparationStepState,
    source_commit: Option<String>,
) -> Result<()> {
    report_preparation_detail(
        authority,
        updates,
        cancel,
        data,
        stage,
        state,
        source_commit,
        None,
    )
    .await
}
/// How often, and for how long, a reopened chat asks GitHub for its files
/// before it stops with the reason on screen. The server stops waiting then too.
const PUT_BACK_RETRY: std::time::Duration = std::time::Duration::from_secs(30);
const PUT_BACK_LIMIT: std::time::Duration = std::time::Duration::from_secs(25 * 60);
/// What git printed for a failed repository step, without this computer's keys.
fn repository_failure_detail(
    updates: &tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    error: &anyhow::Error,
) -> Option<String> {
    zuse_cloud_runtime::repository::git_output::failure_stderr(error).map(|stderr| {
        let boot = updates.borrow();
        let mut stderr = stderr.to_owned();
        for secret in [&boot.runtime_credential, &boot.sealed_transcript_key] {
            if secret.len() >= 4 {
                stderr = stderr.replace(secret.as_str(), "[redacted]");
            }
        }
        tracing::warn!(error = %error, stderr = %stderr, "Cloud repository preparation failed");
        stderr
    })
}
/// A failed repository step also reports what git printed (already bounded
/// and scrubbed by `repository::git_output`), privately to the owner. A server
/// that predates repository logs refuses the field; the stage outcome is then
/// reported without it.
async fn report_repository_failure(
    authority: &Authority,
    updates: &tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    cancel: &CancellationToken,
    data: &std::path::Path,
    error: &anyhow::Error,
) -> Result<()> {
    let detail = repository_failure_detail(updates, error);
    let failed = PreparationStepState::Failed;
    let stage = PreparationStage::Repository;
    match report_preparation_detail(
        authority,
        updates,
        cancel,
        data,
        stage,
        failed,
        None,
        detail.clone(),
    )
    .await
    {
        Err(refused)
            if detail.is_some()
                && refused
                    .downcast_ref::<zuse_cloud_runtime::authority::Failure>()
                    .is_some_and(|f| !f.retryable && f.code == "runtime_authority_unavailable") =>
        {
            report_preparation_detail(authority, updates, cancel, data, stage, failed, None, None)
                .await
        }
        result => result,
    }
}
#[allow(clippy::too_many_arguments)]
async fn report_preparation_detail(
    authority: &Authority,
    updates: &tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    cancel: &CancellationToken,
    data: &std::path::Path,
    stage: PreparationStage,
    state: PreparationStepState,
    source_commit: Option<String>,
    failure_detail: Option<String>,
) -> Result<()> {
    if updates.borrow().launch_intent.is_none() {
        return Ok(());
    }
    send_preparation(
        authority,
        updates,
        cancel,
        data,
        stage,
        state,
        source_commit,
        failure_detail,
    )
    .await
}
/// Reports a step whether or not this start has a first message to run.
#[allow(clippy::too_many_arguments)]
async fn send_preparation(
    authority: &Authority,
    updates: &tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    cancel: &CancellationToken,
    data: &std::path::Path,
    stage: PreparationStage,
    state: PreparationStepState,
    source_commit: Option<String>,
    failure_detail: Option<String>,
) -> Result<()> {
    let boot = updates.borrow().clone();
    if boot.extra.get("rustPreparationVersion") != Some(&serde_json::json!(1)) {
        return Ok(());
    }
    let operation_id = boot
        .extra
        .get("rustAllocationOperationId")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("runtime_preparation_operation_missing"))?
        .to_owned();
    let error_code = if state == PreparationStepState::Failed {
        Some(
            match stage {
                PreparationStage::Repository => "repository_preparation_failed",
                PreparationStage::Environment => "environment_setup_failed",
                PreparationStage::Credentials => "credential_preparation_failed",
                PreparationStage::Agent => zuse_protocol::cloud_computers::AGENT_START_FAILED,
                _ => anyhow::bail!("runtime_preparation_stage_invalid"),
            }
            .to_owned(),
        )
    } else {
        None
    };
    let update = zuse_protocol::cloud_computers::RuntimePreparationUpdate {
        operation_id,
        stage,
        state,
        source_commit,
        error_code,
        log: if let (PreparationStage::Repository, PreparationStepState::Failed, Some(stderr)) =
            (stage, state, failure_detail)
        {
            Some(zuse_protocol::cloud_computers::PreparationLog {
                stdout: String::new(),
                stderr,
                success: false,
                truncated: false,
            })
        } else if stage == PreparationStage::Environment && state != PreparationStepState::Running {
            // Optional diagnostic publication must not change a stage outcome.
            zuse_cloud_runtime::environment::preparation_log(
                data,
                &[&boot.runtime_credential, &boot.sealed_transcript_key],
            )
            .ok()
            .flatten()
        } else {
            None
        },
    };
    loop {
        ensure!(!cancel.is_cancelled(), "runtime_preparation_cancelled");
        let current = updates.borrow().clone();
        match authority.preparation(&current, &update).await {
            Ok(()) => return Ok(()),
            Err(error)
                if supervisor::retryable(&error)
                    && zuse_cloud_runtime::now_ms() < current.runtime_credential_expires_at =>
            {
                tokio::select! { _=cancel.cancelled()=>anyhow::bail!("runtime_preparation_cancelled"), _=tokio::time::sleep(std::time::Duration::from_millis(500))=>{} }
            }
            Err(error) => return Err(error),
        }
    }
}

async fn adopt(
    core: &EngineCore,
    bootstrap: &CloudRuntimeBootstrap,
    checkout: &std::path::Path,
    allow_test: bool,
    command_key: &zuse_cloud_runtime::mailbox::CommandKey,
    authority: &zuse_cloud_runtime::Authority,
    identity_only: bool,
) -> Result<()> {
    let Some(intent) = &bootstrap.launch_intent else {
        if zuse_cloud_runtime::lifecycle::history_missing(core, bootstrap)? {
            zuse_cloud_runtime::lifecycle::restore_lost_history(
                core,
                bootstrap,
                checkout,
                lost_chat_config(bootstrap, allow_test),
            )
            .await?;
        }
        zuse_cloud_runtime::lifecycle::reopen_conversations(core, bootstrap)?;
        return Ok(());
    };
    ensure!(intent.fork_source.is_none(), "runtime_fork_import_required");
    ensure!(
        intent.permissions.is_empty(),
        "runtime_permission_import_required"
    );
    let choice = launch_choice(bootstrap);
    let harness = if let Some(choice) = &choice {
        choice.harness()
    } else if zuse_protocol::cloud_launch::native_agent(&intent.model).is_some() {
        HarnessId::Zuse
    } else {
        HarnessId::try_from(if intent.agent == "claude" {
            "claude-code".into()
        } else {
            intent.agent.clone()
        })
        .map_err(|_| anyhow::anyhow!("runtime_agent_unsupported"))?
    };
    ensure!(
        harness != HarnessId::Mock || allow_test,
        "runtime_test_harness_disabled"
    );
    // "Approve for me" runs on every harness, as on a device: the built-in
    // harness has its own Auto mode (routine Intern actions approved, the
    // rest asked), and an agent without an automatic reviewer asks. Later
    // messages already pass it through unchecked; refusing it only here
    // stopped the computer at startup with the chat stuck in setup.
    let (sandbox, auto) = match intent.runtime_mode.as_ref() {
        Some(CloudRuntimeMode::FullAccess) => (SandboxLevel::DangerFullAccess, true),
        Some(CloudRuntimeMode::Auto) => (SandboxLevel::Auto, false),
        Some(CloudRuntimeMode::AutoAcceptEdits | CloudRuntimeMode::AutoAcceptEditsAndBash) => {
            anyhow::bail!("runtime_permission_mode_requires_port")
        }
        _ => (SandboxLevel::WorkspaceWrite, false),
    };
    let service = core.rpc_service();
    service.handle(methods::MUTATE,serde_json::json!({"op":"createChat","chatId":bootstrap.chat_id,"deviceId":core.device_id,"cwd":checkout,"config":{"harness":harness,"model":choice.as_ref().map_or(&intent.model,|c|&c.model),"reasoning":choice.as_ref().map_or(intent.reasoning,|c|c.reasoning),"modelOptions":choice.as_ref().map_or(serde_json::json!(intent.model_options),|c|serde_json::json!(c.model_options)),"sandbox":sandbox}})).await?;
    if bootstrap.initial_session_id != bootstrap.chat_id {
        service.handle(methods::CREATE_THREAD_SESSION,serde_json::json!({"chatId":bootstrap.initial_session_id,"threadId":bootstrap.chat_id})).await?;
    }
    zuse_cloud_runtime::engine::seed_adoption_titles(
        core,
        &bootstrap.chat_id,
        &bootstrap.initial_session_id,
        &intent.title,
    )?;
    // On disk before the server hears the chat is ready and drops the launch
    // it could be made again from: a computer killed in this second would
    // otherwise come back without its chat (KILL-13).
    core.workspace.flush_checked()?;
    if identity_only {
        return Ok(());
    }
    if bootstrap.extra.get("commandDeliveryMode")
        == Some(&serde_json::json!(zuse_protocol::cloud_task_commands::MODE))
        && bootstrap.extra.get("commandAdmissionVersion")
            == Some(&serde_json::json!(
                zuse_protocol::cloud_task_commands::VERSION
            ))
    {
        // The atomic API admission owns the sole first command and its assets.
        // Initial adoption only installs conversation identity; no local copy
        // of firstMessage or duplicate asset download may dispatch here.
        ensure!(
            intent.first_message.is_none(),
            "cloud_canonical_initial_delivery_conflict"
        );
        return Ok(());
    }
    // A Stop sent while the computer was still preparing has no running turn
    // to cancel; it cancels the first message before it can ever start.
    if core
        .chat_runtime
        .stop_requested(&bootstrap.initial_session_id)?
    {
        return Ok(());
    }
    let fingerprint = command_key.fingerprint(&serde_json::to_vec(intent)?);
    if core.chat_runtime.admitted(
        &bootstrap.initial_session_id,
        &intent.command_id,
        &fingerprint,
    )? {
        return Ok(());
    }
    let mut paths = Vec::new();
    for asset in &intent.attachments {
        let (metadata, bytes) = authority.asset(bootstrap, asset).await?;
        paths.push(core.uploads.import_cloud_asset(&metadata, &bytes)?);
    }
    if let Some(prompt) = &intent.first_message
        && !core.chat_runtime.launch_admitted(
            &bootstrap.initial_session_id,
            &intent.command_id,
            &intent.turn_id,
            prompt,
        )?
    {
        let prompt = zuse_protocol::message_attachments::with_attachments(prompt, &paths);
        let entry: zuse_doc::SessionCommandEntry = serde_json::from_value(
            serde_json::json!({"id":intent.command_id,"payload":{"kind":"run","messageId":intent.turn_id,"request":{"prompt":prompt,"attachments":paths,"harness":harness,"model":intent.model,"reasoning":intent.reasoning,"modelOptions":intent.model_options,"cwd":checkout,"sandbox":sandbox,"autoApprove":auto}},"issuedBy":format!("cloud-mailbox:{fingerprint}"),"issuedAt":zuse_cloud_runtime::now_ms(),"expiresAt":9_007_199_254_740_991i64,"status":"pending"}),
        )?;
        core.chat_runtime
            .admit(&bootstrap.initial_session_id, entry, None)
            .await?;
    }
    Ok(())
}

/// The cloud auth provider id of a launch agent name.
fn provider_id(agent: &str) -> &str {
    if agent == "claude-code" {
        "claude"
    } else {
        agent
    }
}

/// Open the harness bundle store for the agents this runtime registers: the
/// managed catalogs when present, else the selected agent.
#[cfg(unix)]
fn open_harnesses(
    directory: &std::path::Path,
    bootstrap: &zuse_protocol::cloud::CloudRuntimeBootstrap,
    selected: &str,
) -> Option<Arc<zuse_cloud_runtime::harness_updates::Harnesses>> {
    let catalogs: Vec<String> = bootstrap
        .extra
        .get("managedAgentCatalogs")
        .and_then(serde_json::Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();
    let selected = provider_id(selected);
    let agents: Vec<&str> = zuse_protocol::cloud_harness_updates::AGENTS
        .into_iter()
        .filter(|a| {
            if catalogs.is_empty() {
                *a == selected
            } else {
                catalogs.iter().any(|c| c == a)
            }
        })
        .collect();
    match zuse_cloud_runtime::harness_updates::Config::detect(directory, &agents) {
        Ok(config) => Some(zuse_cloud_runtime::harness_updates::Harnesses::open(config)),
        Err(error) => {
            tracing::warn!(%error, "harness_updates_unavailable");
            None
        }
    }
}

/// Each new process of `agent` starts from the bundle adopted at that moment.
#[cfg(unix)]
fn harness_source(
    harnesses: Option<&Arc<zuse_cloud_runtime::harness_updates::Harnesses>>,
    agent: &'static str,
) -> Option<zuse_providers::ExecutableSource> {
    let harnesses = harnesses?.clone();
    Some(Arc::new(move || harnesses.executable(agent)))
}

/// The sealed Launch choice, when the server sent one (runtimes that
/// advertise [`zuse_protocol::cloud_launch::LAUNCH_CHOICE_CAPABILITY`]).
fn launch_choice(
    bootstrap: &CloudRuntimeBootstrap,
) -> Option<zuse_protocol::cloud_launch::LaunchChoice> {
    bootstrap
        .extra
        .get(zuse_protocol::cloud_launch::LAUNCH_CHOICE_KEY)
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

/// What a chat restored without its saved row starts from; every message
/// carries its own model and access level.
fn lost_chat_config(bootstrap: &CloudRuntimeBootstrap, allow_test: bool) -> serde_json::Value {
    let choice = launch_choice(bootstrap);
    let agent = bootstrap
        .extra
        .get("agent")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("claude");
    let harness = match &choice {
        Some(choice) => choice.harness(),
        None if allow_test => HarnessId::Mock,
        None if legacy_native_execution(bootstrap) => HarnessId::Zuse,
        None => HarnessId::try_from(
            if agent == "claude" {
                "claude-code"
            } else {
                agent
            }
            .to_owned(),
        )
        .unwrap_or(HarnessId::ClaudeCode),
    };
    serde_json::json!({
        "harness": harness,
        "model": choice.as_ref().map_or("", |c| c.model.as_str()),
        "reasoning": choice.as_ref().and_then(|c| c.reasoning),
        "modelOptions": choice.as_ref().map_or(serde_json::json!({}), |c| serde_json::json!(c.model_options)),
        "sandbox": SandboxLevel::WorkspaceWrite,
    })
}

/// The bootstrap's agent key for a chosen agent.
fn agent_key(agent: HarnessId) -> &'static str {
    match agent {
        HarnessId::Zuse => "zuse",
        HarnessId::Codex => "codex",
        HarnessId::Grok => "grok",
        HarnessId::Antigravity => "antigravity",
        _ => "claude",
    }
}

/// Servers without the Launch choice: infer native execution from the
/// sealed Zuse catalog.
fn legacy_native_execution(bootstrap: &CloudRuntimeBootstrap) -> bool {
    bootstrap
        .extra
        .get("managedAgentCatalogs")
        .and_then(|c| c.get("zuse"))
        .is_some_and(|c| {
            c["models"].as_array().is_some_and(|models| {
                models.iter().any(|m| {
                    m["id"]
                        .as_str()
                        .and_then(zuse_protocol::cloud_launch::native_agent)
                        .is_some()
                })
            })
        })
}

#[cfg(test)]
mod adoption_tests {
    use super::*;

    fn core(root: &std::path::Path) -> EngineCore {
        EngineCore::assemble_with_profile(
            EngineProfile::legacy_personal(root, "owner")
                .with_durable_command_commits()
                .with_managed_recovery(),
            Arc::new(zuse_engine::HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap()
    }

    /// INVARIANT KILL-13: the server drops the launch once the chat is
    /// adopted, so adopting ends with the chat on disk. A computer killed in
    /// that second comes back with it.
    #[tokio::test]
    async fn an_adopted_chat_survives_a_kill_in_the_same_second() {
        for session in ["chat", "conversation"] {
            let dir = tempfile::tempdir().unwrap();
            let boot: CloudRuntimeBootstrap = serde_json::from_value(serde_json::json!({
                "workspaceId":"task","zuseAccountId":"owner","chatId":"chat","initialSessionId":session,
                "runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,
                "runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid",
                "gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic",
                "launchIntent":{"commandId":"command","turnId":"turn","title":"Fixture","agent":"mock","model":"fixture","permissions":[]}
            }))
            .unwrap();
            let key = zuse_cloud_runtime::mailbox::CommandKey::parse(
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            )
            .unwrap();
            let authority = zuse_cloud_runtime::Authority::new("http://127.0.0.1:9/").unwrap();
            let first = core(dir.path());
            adopt(&first, &boot, dir.path(), true, &key, &authority, true)
                .await
                .unwrap();
            // Killed: no shutdown and no debounced save, only what is on disk.
            let killed = tempfile::tempdir().unwrap();
            let copied = std::process::Command::new("cp")
                .arg("-a")
                .arg(dir.path().join("."))
                .arg(killed.path())
                .status()
                .unwrap();
            assert!(copied.success());
            let again = core(killed.path());
            assert!(
                !zuse_cloud_runtime::lifecycle::history_missing(&again, &boot).unwrap(),
                "{session}"
            );
            again.shutdown().await;
            first.shutdown().await;
        }
    }
}
