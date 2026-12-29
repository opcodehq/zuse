use super::*;
use serde_json::{Value, json};
use zuse_i18n::Locale;
use zuse_protocol::methods;
use zuse_rpc::{RpcError, RpcReply, RpcService};

fn l10n() -> Localizer {
    Localizer::default()
}

/// An engine that answers with what a real one would, private parts included.
struct FakeEngine {
    version: &'static str,
    network: Value,
}

#[async_trait::async_trait]
impl RpcService for FakeEngine {
    async fn handle(&self, method: &str, _: Value) -> Result<RpcReply, RpcError> {
        Ok(match method {
            methods::UPDATE_STATUS => RpcReply::Stream(
                futures::stream::iter([json!({"currentVersion": self.version})]).boxed(),
            ),
            methods::DIRECT_ACCESS_STATUS => RpcReply::Value(self.network.clone()),
            methods::MANAGED_HOST_STATUS => RpcReply::Value(json!({
                "enabled": true, "accountMatches": true, "tunnelRunning": true,
                "label": "Ada's laptop", "endpoint": {"httpBaseUrl": "https://ada.example.test"},
            })),
            methods::LIST_PAIRINGS => RpcReply::Value(json!([
                {"id": "1", "label": "Ada's phone", "createdAt": 1, "expiresAt": null, "pairedAt": 2},
                {"id": "2", "label": "unused link", "createdAt": 1, "expiresAt": 9, "pairedAt": null},
            ])),
            other => return Err(RpcError::Failed(format!("unexpected {other}"))),
        })
    }
}

fn answering(version: &'static str, network: Value) -> Engine {
    let service = Arc::new(FakeEngine { version, network });
    Engine::Answers(zuse_rpc::memory_client(service).into())
}

fn network() -> Value {
    json!({
        "enabled": true, "running": true, "error": null,
        "routes": [
            {"kind": "lan", "origin": "https://192.0.2.7:27657"},
            {"kind": "lan", "origin": "https://192.0.2.8:27657"},
            {"kind": "tailnet", "origin": "https://ada-laptop.tail.example.test"},
        ],
    })
}

fn found(engine: Engine) -> futures::future::Shared<BoxFuture<'static, Engine>> {
    futures::future::ready(engine).boxed().shared()
}

/// Nothing listens there, so no test asks the internet for a release.
const NO_FEED: &str = "http://127.0.0.1:9";

#[tokio::test(flavor = "multi_thread")]
async fn a_report_covers_everything_and_names_nobody() {
    let home = tempfile::tempdir().unwrap();
    let data_dir = home.path().join("ada-data");
    std::fs::create_dir(&data_dir).unwrap();
    let report = examine(
        Subject {
            data_dir: data_dir.clone(),
            edge_url: NO_FEED.into(),
            engine: futures::future::ready(answering("0.1.0", network())).boxed(),
        },
        &l10n(),
    )
    .await;
    let ids: Vec<_> = report
        .checks
        .iter()
        .map(|check| check.id.as_str())
        .collect();
    for id in [
        "zuse",
        "engine",
        "account",
        "data-folder",
        "disk-space",
        "git",
        "github-cli",
        "remote-access",
    ] {
        assert_eq!(ids.iter().filter(|found| **found == id).count(), 1, "{id}");
    }
    assert!(ids.iter().any(|id| id.starts_with("agent")), "{ids:?}");
    for check in &report.checks {
        assert_eq!(
            check.fix.is_none(),
            check.status == Status::Fine,
            "{check:?}"
        );
    }

    let text = serde_json::to_string(&report).unwrap().to_lowercase();
    let own_home = std::env::var("HOME").unwrap_or_else(|_| "/nobody".into());
    let private = [
        "ada",
        "192.0.2",
        "example.test",
        "unused link",
        &own_home.to_lowercase(),
        &home.path().to_string_lossy().to_lowercase(),
        "\u{2068}",
    ];
    for private in private {
        assert!(!text.contains(private), "{private} is in {text}");
    }
    assert_eq!(
        std::fs::read_dir(&data_dir).unwrap().count(),
        0,
        "a check wrote to the data folder"
    );
}

#[tokio::test(start_paused = true)]
async fn a_check_that_hangs_only_loses_its_own_line() {
    let l10n = l10n();
    let (stuck, done) = tokio::join!(
        one("stuck", "Stuck".into(), &l10n, std::future::pending()),
        one("done", "Done".into(), &l10n, async { fine("1.0".into()) }),
    );
    assert_eq!(stuck[0].status, Status::Warning);
    assert_eq!(stuck[0].detail, "Took too long to answer.");
    assert_eq!(done[0].detail, "1.0");
}

#[tokio::test]
async fn the_engine_answers_is_older_is_silent_or_is_not_there() {
    let l10n = l10n();
    let current = zuse_update::current_version();
    for (engine, status, says) in [
        (answering(current, json!({})), Status::Fine, "answering"),
        (answering("0.1.0", json!({})), Status::Warning, "0.1.0"),
        (
            Engine::Silent { port: 27654 },
            Status::Problem,
            "port 27654",
        ),
        (
            Engine::Stopped {
                port: 27654,
                port_taken: true,
            },
            Status::Warning,
            "another program",
        ),
        (
            Engine::Stopped {
                port: 27654,
                port_taken: false,
            },
            Status::Warning,
            "Not running",
        ),
    ] {
        let found = zuse::engine(found(engine), &l10n).await;
        assert_eq!(found.status, status, "{}", found.detail);
        assert!(
            without_marks(&found.detail).contains(says),
            "{}",
            found.detail
        );
    }
}

fn without_marks(text: &str) -> String {
    text.replace(['\u{2068}', '\u{2069}'], "")
}

#[tokio::test]
async fn remote_access_names_the_networks_once_and_counts_paired_devices() {
    let l10n = l10n();
    let check = |network| zuse::remote_access(found(answering("1.0.0", network)), &l10n);
    let on = check(network()).await;
    assert_eq!(
        without_marks(&on.detail),
        "On: Local network, Tailscale, Zuse account. Paired devices: 1"
    );
    let mut broken = network();
    broken["running"] = false.into();
    assert_eq!(check(broken).await.status, Status::Warning);
}

#[tokio::test]
async fn the_data_folder_is_new_ready_or_closed_to_this_user() {
    let l10n = l10n();
    let home = tempfile::tempdir().unwrap();
    let new = computer::data_folder(&home.path().join("later"), &l10n).await;
    assert_eq!(new.status, Status::Fine);
    assert!(!home.path().join("later").exists());
    let ready = computer::data_folder(home.path(), &l10n).await;
    assert_eq!(ready.status, Status::Fine);
    let file = home.path().join("file");
    std::fs::write(&file, "").unwrap();
    let closed = computer::data_folder(&file, &l10n).await;
    assert_eq!(closed.status, Status::Problem);
}

#[tokio::test]
async fn a_damaged_sign_in_is_a_problem_and_none_is_fine() {
    let l10n = l10n();
    let home = tempfile::tempdir().unwrap();
    assert_eq!(zuse::account(home.path(), &l10n).await.status, Status::Fine);
    std::fs::create_dir(home.path().join("account")).unwrap();
    std::fs::write(home.path().join("account/session.json"), "{").unwrap();
    let damaged = zuse::account(home.path(), &l10n).await;
    assert_eq!(damaged.status, Status::Problem);
    assert!(damaged.fix.unwrap().contains("zuse login"));
}

#[test]
fn every_language_has_every_line() {
    for locale in Locale::ALL {
        let l10n = Localizer::new(locale);
        for text in [
            m::version_available(&l10n, "2.0.0", "1.0.0"),
            m::engine_silent(&l10n, "27654"),
            m::fix_run(&l10n, "zuse login"),
            m::remote_on(&l10n, "2", "Tailscale"),
            m::summary_problems(&l10n, "1", "2"),
        ] {
            assert!(
                !text.starts_with("doctor-") && !text.contains('$'),
                "{text}"
            );
        }
    }
}
