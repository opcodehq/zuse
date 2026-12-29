//! Who can listen on this computer, as its engine reports it, and who the
//! person chose.
use crate::settings;
use crate::state::EngineHandle;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use std::time::Duration;
use zuse_protocol::dictation::{
    ChangeDictationModel, ChangeDictationWords, DictationModelAction, DictationOption,
    DictationOptions, DictationReadiness, DictationSource,
};
use zuse_protocol::methods;
use zuse_rpc::RpcError;

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) enum Offer {
    /// The engine has not answered yet.
    #[default]
    Asking,
    Options(DictationOptions),
    /// This computer's engine is from before it could listen itself.
    Outdated,
}

#[derive(Default)]
pub(crate) struct Sources {
    pub offer: Offer,
    /// Why the last change to a model didn't go through.
    pub error: Option<String>,
    engine: Option<EngineHandle>,
    watching: Option<Task<()>>,
}

struct Shared(Entity<Sources>);
impl Global for Shared {}

/// Observe this to follow downloads. [`refresh`] keeps it current.
pub(crate) fn shared(cx: &mut App) -> Entity<Sources> {
    if !cx.has_global::<Shared>() {
        let sources = cx.new(|_| Sources::default());
        cx.set_global(Shared(sources));
    }
    cx.global::<Shared>().0.clone()
}

/// Follows this computer's engine. The microphone is here, so its audio stays
/// here whichever computer the chat runs on.
pub(crate) fn refresh(cx: &mut App) {
    let engine = crate::computers::local_engine(cx);
    shared(cx).update(cx, |sources, cx| sources.follow(engine, cx));
}

/// Who listens: the person's choice, or this computer when they made none.
pub(crate) fn chosen(cx: &App) -> Option<DictationSource> {
    let settings = settings::current(cx);
    settings
        .dictation_source
        .filter(|source| *source != DictationSource::Unknown)
        // Turned on when Codex was the only way, and described as such.
        .or(settings.dictation_enabled.then_some(DictationSource::Codex))
        .or_else(|| Some(options(cx)?.preferred()?.source))
}

pub(crate) fn options(cx: &App) -> Option<&DictationOptions> {
    match &cx.try_global::<Shared>()?.0.read(cx).offer {
        Offer::Options(options) => Some(options),
        Offer::Asking | Offer::Outdated => None,
    }
}

/// The choice a setup is about: the chosen one while it is there, else the
/// computer itself.
pub(crate) fn pending(cx: &App) -> Option<DictationOption> {
    let options = options(cx)?;
    chosen(cx)
        .and_then(|source| options.get(source))
        .filter(|option| option.source.on_device())
        .or_else(|| options.preferred())
        .copied()
}

pub(crate) fn choose(source: DictationSource, cx: &mut App) {
    settings::update(settings::SavePolicy::Immediate, cx, |settings| {
        settings.dictation_enabled = true;
        settings.dictation_source = Some(source);
    });
}

pub(crate) fn turn_off(cx: &mut App) {
    settings::update(settings::SavePolicy::Immediate, cx, |settings| {
        settings.dictation_enabled = false;
    });
}

/// Whether the microphone can listen now. When the computer is ready, the very
/// first press turns dictation on: audio stays here, so there is nothing to
/// ask. Once the person turned it off, only they turn it on again.
pub(crate) fn ready(cx: &mut App) -> bool {
    let Some(source) = chosen(cx) else {
        return false;
    };
    let enabled = super::enabled(cx);
    if source == DictationSource::Codex {
        return enabled;
    }
    match options(cx) {
        // The engine refuses a source it can't use, so nothing is lost by
        // starting before it has listed them.
        None => enabled && shared(cx).read(cx).offer == Offer::Asking,
        Some(options) => {
            let ready = options
                .get(source)
                .is_some_and(|option| option.readiness == DictationReadiness::Ready);
            if ready && !enabled && settings::current(cx).dictation_source.is_none() {
                choose(source, cx);
                return true;
            }
            ready && enabled
        }
    }
}

pub(crate) fn change(source: DictationSource, action: DictationModelAction, cx: &mut App) {
    shared(cx).update(cx, |sources, cx| sources.change(source, action, cx));
}

/// Adds or forgets one of the person's words. The list comes back through
/// [`shared`]; a refusal says why.
pub(crate) fn change_words(
    change: &ChangeDictationWords,
    cx: &mut App,
) -> Task<Result<(), String>> {
    let engine = shared(cx).read(cx).engine.clone();
    let params = serde_json::json!(change);
    cx.background_executor().spawn(async move {
        let Some(engine) = engine else {
            return Err(RpcError::Closed.to_string());
        };
        let changed = engine
            .client()
            .call(methods::CHANGE_DICTATION_WORDS, params);
        changed.await.map(drop).map_err(|error| error.to_string())
    })
}

impl Sources {
    fn follow(&mut self, engine: Option<EngineHandle>, cx: &mut Context<Self>) {
        let same = match (&self.engine, &engine) {
            (Some(current), Some(engine)) => current.same_connection(engine),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.engine.clone_from(&engine);
        self.offer = Offer::Asking;
        self.watching = engine.map(|engine| {
            cx.spawn(async move |this, cx| {
                loop {
                    let subscribed = engine
                        .client()
                        .subscribe_checked(methods::WATCH_DICTATION, serde_json::json!({}))
                        .await;
                    match subscribed {
                        Ok(mut stream) => {
                            while let Some(value) = stream.recv().await {
                                let Ok(options) = serde_json::from_value(value) else {
                                    continue;
                                };
                                let shown = this.update(cx, |sources, cx| {
                                    sources.offer = Offer::Options(options);
                                    cx.notify();
                                });
                                if shown.is_err() {
                                    return;
                                }
                            }
                        }
                        Err(RpcError::UnknownMethod(_)) => {
                            this.update(cx, |sources, cx| {
                                sources.offer = Offer::Outdated;
                                cx.notify();
                            })
                            .ok();
                            return;
                        }
                        Err(_) => {}
                    }
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                }
            })
        });
    }

    fn change(
        &mut self,
        source: DictationSource,
        action: DictationModelAction,
        cx: &mut Context<Self>,
    ) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let params = serde_json::json!(ChangeDictationModel { source, action });
            let changed = engine
                .client()
                .call(methods::CHANGE_DICTATION_MODEL, params)
                .await;
            if let Err(error) = changed {
                this.update(cx, |sources, cx| {
                    sources.error = Some(error.to_string());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }
}

/// Review fixtures and tests: the choices as an engine would report them, with
/// the computer's own model in `state`.
#[cfg(any(test, feature = "browser-fixture"))]
pub(crate) fn fixture(state: &str, cx: &mut App) {
    use zuse_protocol::dictation::{DictationWord, DownloadProblem};
    let size = 334_728_224;
    let local = match state {
        "ready" | "off" => DictationReadiness::Ready,
        "downloading" => DictationReadiness::Downloading {
            received: Some(142_000_000),
        },
        "checking" => DictationReadiness::Checking,
        "failed" => DictationReadiness::Failed {
            problem: DownloadProblem::Connection,
        },
        _ => DictationReadiness::NeedsDownload,
    };
    let option = |source, readiness, size| DictationOption {
        source,
        readiness,
        size,
    };
    let word = |write: &str, heard: &[&str]| DictationWord {
        write: write.into(),
        heard: heard.iter().map(|heard| (*heard).into()).collect(),
    };
    let words = match state {
        "ready" => vec![
            word("Tokio", &[]),
            word("Postgres", &["posters"]),
            word("LiveKit", &[]),
            word("Serde", &[]),
            word("Zoë", &["Zoey", "Zoe"]),
            word("struct", &["struck"]),
        ],
        _ => Vec::new(),
    };
    let offer = match state {
        "outdated" => Offer::Outdated,
        "none" => Offer::Options(DictationOptions {
            options: Vec::new(),
            words: Some(Vec::new()),
        }),
        _ => Offer::Options(DictationOptions {
            options: vec![
                option(DictationSource::Local, local, Some(size)),
                option(
                    DictationSource::LocalMultilingual,
                    DictationReadiness::NeedsDownload,
                    Some(619_628_096),
                ),
                option(DictationSource::Codex, DictationReadiness::Ready, None),
            ],
            words: Some(words),
        }),
    };
    shared(cx).update(cx, |sources, cx| {
        sources.offer = offer;
        cx.notify();
    });
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod tests;
