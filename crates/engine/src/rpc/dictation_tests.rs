use super::*;
use crate::{EngineCore, EngineProfile};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn local() -> DictationOption {
    DictationOption {
        source: DictationSource::Local,
        readiness: DictationReadiness::NeedsDownload,
        size: Some(9),
    }
}

fn sources(item: &Value) -> Vec<String> {
    item["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|option| option["source"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(start_paused = true)]
async fn the_choices_follow_the_model_and_a_codex_sign_in() {
    let (on_device, seen) = watch::channel(DictationOptions {
        options: vec![local()],
        words: None,
    });
    let signed_in = Arc::new(AtomicBool::new(false));
    let codex = signed_in.clone();
    let options = options(seen, move || codex.load(Ordering::Relaxed));
    tokio::pin!(options);
    assert_eq!(sources(&options.next().await.unwrap()), ["local"]);

    on_device.send_modify(|options| options.options[0].readiness = DictationReadiness::Ready);
    let item = options.next().await.unwrap();
    assert_eq!(item["options"][0]["readiness"]["state"], "ready");

    signed_in.store(true, Ordering::Relaxed);
    assert_eq!(sources(&options.next().await.unwrap()), ["local", "codex"]);
}

#[tokio::test(start_paused = true)]
async fn an_engine_that_cannot_listen_still_offers_codex() {
    let nothing = watch::channel(DictationOptions::default()).1;
    let signed_in = Arc::new(AtomicBool::new(false));
    let codex = signed_in.clone();
    let options = options(nothing, move || codex.load(Ordering::Relaxed));
    tokio::pin!(options);
    assert!(sources(&options.next().await.unwrap()).is_empty());
    signed_in.store(true, Ordering::Relaxed);
    assert_eq!(sources(&options.next().await.unwrap()), ["codex"]);
}

#[tokio::test]
async fn listening_on_this_computer_never_becomes_codex() {
    let folder = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(folder.path()).unwrap(),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let rpc = core.rpc_service();
    let mut recording = vec![0; WAV_HEADER];
    recording[..4].copy_from_slice(b"RIFF");
    recording[4..8].copy_from_slice(&36_u32.to_le_bytes());
    recording[8..16].copy_from_slice(b"WAVEfmt ");
    recording[16..36].copy_from_slice(&[
        16, 0, 0, 0, 1, 0, 1, 0, 128, 62, 0, 0, 0, 125, 0, 0, 2, 0, 16, 0,
    ]);
    recording[36..40].copy_from_slice(b"data");
    let audio = STANDARD.encode(recording);
    for source in ["codex", "something-newer", "local"] {
        let params = json!({"source": source, "audio": audio});
        let reason = match rpc.handle(methods::DICTATE, params).await {
            Err(RpcError::Failed(reason)) => reason,
            Err(error) => panic!("{source}: {error}"),
            Ok(_) => panic!("{source} was accepted"),
        };
        // Refused before any sign-in is looked at.
        assert!(!reason.contains("Codex"), "{reason}");
    }
}
