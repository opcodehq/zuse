use super::*;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::StreamExt as _;
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::AtomicUsize;

const BODY: &[u8] = b"a very small speech model";

/// What the file server does with the next request.
#[derive(Clone, Copy)]
enum Server {
    Whole,
    /// Sends half, then drops the connection once.
    DropsOnce,
    Refuses,
    NeverAnswers,
}

#[derive(Clone)]
struct Files {
    server: Server,
    requests: Arc<AtomicUsize>,
    ranges: Arc<Mutex<Vec<String>>>,
}

async fn serve(State(files): State<Files>, headers: HeaderMap) -> Response {
    let request = files.requests.fetch_add(1, Ordering::Relaxed);
    let range = headers
        .get(header::RANGE)
        .and_then(|range| range.to_str().ok())
        .map(str::to_owned);
    let from = range
        .as_deref()
        .and_then(|range| {
            range
                .strip_prefix("bytes=")?
                .strip_suffix('-')?
                .parse()
                .ok()
        })
        .unwrap_or(0);
    files.ranges.lock().unwrap().extend(range);
    match files.server {
        Server::Refuses => StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Server::NeverAnswers => std::future::pending().await,
        Server::DropsOnce if request == 0 => {
            let half = futures::stream::iter([Ok(BODY[..BODY.len() / 2].to_vec())]);
            let drop = futures::stream::once(async {
                // The server only sends the half once the body has no more
                // to give for now.
                tokio::task::yield_now().await;
                Err(std::io::Error::other("dropped"))
            });
            axum::body::Body::from_stream(half.chain(drop)).into_response()
        }
        _ if from > 0 => (StatusCode::PARTIAL_CONTENT, BODY[from..].to_vec()).into_response(),
        _ => BODY.to_vec().into_response(),
    }
}

struct Fixture {
    speech: Speech,
    files: Files,
    home: tempfile::TempDir,
}

impl Fixture {
    async fn new(server: Server) -> Self {
        Self::expecting(server, BODY).await
    }

    async fn expecting(server: Server, body: &[u8]) -> Self {
        let files = Files {
            server,
            requests: Arc::default(),
            ranges: Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let router = axum::Router::new()
            .fallback(serve)
            .with_state(files.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        let home = tempfile::tempdir().unwrap();
        let model = Model {
            source: Source::Local,
            file: "model.gguf".into(),
            url: format!("http://{address}/model.gguf"),
            size: body.len() as u64,
            sha256: format!("{:x}", Sha256::digest(body)),
        };
        let speech = Speech::with(
            home.path().join("recognizer"),
            home.path().join("speech"),
            vec![model],
            Duration::from_millis(200),
        );
        Self {
            speech,
            files,
            home,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.home.path().join("speech").join(name)
    }

    fn readiness(&self) -> Readiness {
        self.speech.readiness(Source::Local).unwrap()
    }

    async fn until(&self, wanted: Readiness) {
        let mut options = self.speech.watch();
        let reached = options.wait_for(|seen| seen.options[0].readiness == wanted);
        tokio::time::timeout(Duration::from_secs(20), reached)
            .await
            .unwrap_or_else(|_| panic!("still {:?}", self.readiness()))
            .unwrap();
    }
}

#[tokio::test]
async fn downloading_ends_with_the_whole_file_in_place() {
    let fixture = Fixture::new(Server::Whole).await;
    assert_eq!(fixture.readiness(), Readiness::NeedsDownload);
    fixture.speech.download(Source::Local).unwrap();
    assert_eq!(
        fixture.readiness(),
        Readiness::Downloading { received: Some(0) }
    );
    fixture.speech.download(Source::Local).unwrap();
    fixture.until(Readiness::Ready).await;
    assert_eq!(std::fs::read(fixture.file("model.gguf")).unwrap(), BODY);
    assert!(!fixture.file("model.gguf.part").exists());
    assert_eq!(fixture.files.requests.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_dropped_connection_continues_where_it_stopped() {
    let fixture = Fixture::new(Server::DropsOnce).await;
    fixture.speech.download(Source::Local).unwrap();
    fixture.until(Readiness::Ready).await;
    assert_eq!(std::fs::read(fixture.file("model.gguf")).unwrap(), BODY);
    let ranges = fixture.files.ranges.lock().unwrap().clone();
    assert_eq!(ranges, [format!("bytes={}-", BODY.len() / 2)]);
}

#[tokio::test]
async fn a_file_that_is_not_the_pinned_one_is_deleted() {
    let same_size: Vec<u8> = BODY.iter().rev().copied().collect();
    let fixture = Fixture::expecting(Server::Whole, &same_size).await;
    fixture.speech.download(Source::Local).unwrap();
    fixture
        .until(Readiness::Failed {
            problem: DownloadProblem::Checksum,
        })
        .await;
    assert!(!fixture.file("model.gguf").exists());
    assert!(!fixture.file("model.gguf.part").exists());
}

#[tokio::test(start_paused = true)]
async fn a_server_that_refuses_reads_as_a_connection_problem() {
    let fixture = Fixture::new(Server::Refuses).await;
    let mut options = fixture.speech.watch();
    fixture.speech.download(Source::Local).unwrap();
    // No time limit: the paused clock runs ahead of the real connection.
    let failed = Readiness::Failed {
        problem: DownloadProblem::Connection,
    };
    let seen = options.wait_for(|seen| seen.options[0].readiness == failed);
    seen.await.unwrap();
}

#[tokio::test]
async fn cancelling_deletes_what_arrived() {
    let fixture = Fixture::new(Server::NeverAnswers).await;
    std::fs::create_dir_all(fixture.file("")).unwrap();
    std::fs::write(fixture.file("model.gguf.part"), &BODY[..4]).unwrap();
    fixture.speech.download(Source::Local).unwrap();
    fixture.speech.cancel(Source::Local);
    fixture.until(Readiness::NeedsDownload).await;
    assert!(!fixture.file("model.gguf.part").exists());
}

#[tokio::test]
async fn nothing_listens_before_its_model_is_there() {
    let fixture = Fixture::new(Server::Whole).await;
    let heard = fixture.speech.transcribe(Source::Local, &[0; 4]).await;
    assert_eq!(heard, Err(SpeechError::NotDownloaded));
    let heard = fixture.speech.transcribe(Source::System, &[0; 4]).await;
    assert_eq!(heard, Err(SpeechError::Unavailable));
}

#[tokio::test]
async fn the_system_is_offered_before_a_model() {
    let fixture = Fixture::new(Server::Whole).await;
    fixture.speech.offer(apple::Preferred {
        locale: "en-US".into(),
        installed: true,
    });
    let options = fixture.speech.watch().borrow().options.clone();
    assert_eq!(options[0].source, Source::System);
    assert_eq!(options[0].readiness, Readiness::Ready);
    assert_eq!(options[1].source, Source::Local);
}

#[tokio::test]
async fn own_words_are_kept_and_everyone_watching_sees_them() {
    use zuse_protocol::dictation::{ChangeDictationWords, DictationWord};
    let fixture = Fixture::new(Server::Whole).await;
    let mut seen = fixture.speech.watch();
    let word = DictationWord {
        write: "Tokio".into(),
        heard: Vec::new(),
    };
    let save = ChangeDictationWords::Save(word.clone());
    fixture.speech.change_words(&save).unwrap();
    assert!(seen.has_changed().unwrap());
    assert_eq!(seen.borrow_and_update().words, Some(vec![word]));
    assert_eq!(fixture.speech.spell(" Use Tokyo. "), "Use Tokio.");

    let restarted = Speech::with(
        PathBuf::new(),
        fixture.file(""),
        Vec::new(),
        Duration::from_millis(200),
    );
    assert_eq!(restarted.spell("Tokyo"), "Tokio");

    let remove = ChangeDictationWords::Remove("tokio".into());
    fixture.speech.change_words(&remove).unwrap();
    assert_eq!(fixture.speech.spell("Tokyo"), "Tokyo");
    assert_eq!(seen.borrow_and_update().words, Some(Vec::new()));
}

#[tokio::test]
async fn open_workspaces_share_one_list_of_words() {
    use zuse_protocol::dictation::{ChangeDictationWords, DictationWord};
    let home = tempfile::tempdir().unwrap();
    let [one, other] = [(); 2].map(|()| Speech::shared(home.path()).unwrap());
    for (speech, write) in [(&one, "Tokio"), (&other, "Serde")] {
        let word = DictationWord {
            write: write.into(),
            heard: Vec::new(),
        };
        speech
            .change_words(&ChangeDictationWords::Save(word))
            .unwrap();
    }
    assert_eq!(one.watch().borrow().words.as_ref().unwrap().len(), 2);
}

/// A recognizer that notes each start, answers with how much it heard, hangs
/// on 6 bytes and crashes on 8.
#[cfg(unix)]
mod recognizer {
    use super::*;

    const SCRIPT: &str = r#"#!/bin/sh
echo start >> "$(dirname "$0")/starts"
read -r recognizer
echo '"ready"'
while read -r phrase; do
  bytes=$(echo "$phrase" | tr -dc 0-9)
  dd bs=1 count="$bytes" > /dev/null 2>&1
  [ "$bytes" = 6 ] && exec sleep 60
  [ "$bytes" = 8 ] && exit 1
  echo "{\"text\":\" heard $bytes \"}"
done
"#;

    async fn ready() -> Fixture {
        use std::os::unix::fs::PermissionsExt as _;
        let fixture = Fixture::new(Server::Whole).await;
        let program = fixture.home.path().join("recognizer");
        std::fs::write(&program, SCRIPT).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        fixture.speech.download(Source::Local).unwrap();
        fixture.until(Readiness::Ready).await;
        fixture
    }

    fn starts(home: &Path) -> usize {
        std::fs::read_to_string(home.join("starts")).map_or(0, |starts| starts.lines().count())
    }

    async fn hear(fixture: &Fixture, bytes: usize) -> Result<String, SpeechError> {
        let pcm = vec![0; bytes];
        fixture.speech.transcribe(Source::Local, &pcm).await
    }

    #[tokio::test]
    async fn phrases_share_one_recognizer_that_leaves_when_idle() {
        let fixture = ready().await;
        // The download gets it ready.
        assert!(fixture.speech.0.worker.lock().await.is_some());
        fixture.speech.warm(Source::Local).await.unwrap();
        let (first, second) = tokio::join!(hear(&fixture, 2), hear(&fixture, 4));
        assert_eq!(first.unwrap(), "heard 2");
        assert_eq!(second.unwrap(), "heard 4");
        assert_eq!(starts(fixture.home.path()), 1);
        assert!(fixture.speech.0.worker.lock().await.is_some());

        tokio::time::sleep(Duration::from_millis(600)).await;
        assert!(fixture.speech.0.worker.lock().await.is_none());
        assert_eq!(hear(&fixture, 2).await.unwrap(), "heard 2");
        assert_eq!(starts(fixture.home.path()), 2);
    }

    #[tokio::test]
    async fn giving_up_on_a_phrase_ends_its_recognizer() {
        let fixture = ready().await;
        let hung = tokio::time::timeout(Duration::from_millis(500), hear(&fixture, 6)).await;
        assert!(hung.is_err());
        assert!(fixture.speech.0.worker.lock().await.is_none());
        assert_eq!(hear(&fixture, 2).await.unwrap(), "heard 2");
    }

    #[tokio::test]
    async fn a_crash_costs_one_phrase() {
        let fixture = ready().await;
        assert_eq!(hear(&fixture, 8).await, Err(SpeechError::Stopped));
        assert_eq!(hear(&fixture, 2).await.unwrap(), "heard 2");
    }

    #[tokio::test]
    async fn a_model_deleted_by_hand_can_still_be_removed() {
        let fixture = ready().await;
        std::fs::remove_file(fixture.file("model.gguf")).unwrap();
        fixture.speech.remove(Source::Local).await.unwrap();
        assert_eq!(fixture.readiness(), Readiness::NeedsDownload);
    }

    #[tokio::test]
    async fn removing_a_model_deletes_it_and_ends_its_recognizer() {
        let fixture = ready().await;
        hear(&fixture, 2).await.unwrap();
        fixture.speech.remove(Source::Local).await.unwrap();
        assert_eq!(fixture.readiness(), Readiness::NeedsDownload);
        assert!(!fixture.file("model.gguf").exists());
        assert!(fixture.speech.0.worker.lock().await.is_none());
        assert_eq!(hear(&fixture, 2).await, Err(SpeechError::NotDownloaded));
    }
}
