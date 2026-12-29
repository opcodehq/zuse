//! Microphone capture belongs to this viewport. Recordings go to this
//! computer's engine, which listens itself or, when the person chose that,
//! asks Codex. They never enter chat documents.
use std::ops::Range;
use std::time::{Duration, Instant};
use zuse_protocol::dictation::{Dictate, DictationSource, WarmDictation};
use zuse_protocol::methods;

pub(crate) mod glass;
mod meter;
mod model;
pub(crate) mod setup;
pub(crate) mod sources;
pub(crate) mod waveform;
mod words;
pub(crate) use meter::{Bar, FLOOR, Meter};
pub(crate) use model::{card, enabled, init};

/// Time without new words after the recording ended. A slow computer can need
/// most of it for one long phrase.
pub(crate) const FINALIZE_TIMEOUT: Duration = Duration::from_secs(180);
/// A confirmed account is reused briefly so hovering again skips the check.
pub(crate) const READY_REUSE: Duration = Duration::from_secs(30);

/// The account check started ahead of a click. Only success is remembered:
/// after a failure the next hover checks again.
#[derive(Debug, Default)]
pub(crate) struct Readiness {
    confirmed: Option<Instant>,
    checking: bool,
}
impl Readiness {
    /// True when a check should start now.
    pub fn begin(&mut self, now: Instant) -> bool {
        let fresh = self
            .confirmed
            .is_some_and(|at| now.saturating_duration_since(at) < READY_REUSE);
        if self.checking || fresh {
            return false;
        }
        self.checking = true;
        true
    }
    pub fn settle(&mut self, ready: bool, now: Instant) {
        self.checking = false;
        self.confirmed = ready.then_some(now);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "kind", content = "text", rename_all = "snake_case")]
pub(crate) enum Event {
    Listening,
    Finalizing,
    Partial(String),
    Final(String),
    /// The microphone produced no audio at all, unlike silence (`Final("")`).
    NoAudio,
    Denied(String),
    Unavailable(String),
    Failed(String),
    Cancelled,
}

/// Implementations and their callbacks are owned by the UI thread. Tests inject
/// a fake; permission prompts and microphone access are never needed in CI.
pub(crate) trait Transcriber {
    fn poll(&mut self) -> Option<Event>;
    fn finish(&mut self);
    /// Peak input RMS since the previous call, for the live waveform.
    fn level(&mut self) -> f32 {
        0.0
    }
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn zuse_microphone_permission() -> i32;
    fn zuse_request_microphone();
    fn zuse_microphone_window() -> usize;
}
fn permission() -> i32 {
    #[cfg(target_os = "macos")]
    {
        unsafe { zuse_microphone_permission() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        1
    }
}
pub(crate) fn permission_pending() -> bool {
    permission() == 0
}
fn origin_window() -> usize {
    #[cfg(target_os = "macos")]
    {
        unsafe { zuse_microphone_window() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        1
    }
}
struct Native {
    pending: Option<Event>,
    origin_window: usize,
    engine: Option<crate::state::EngineHandle>,
    source: DictationSource,
    device: Option<String>,
    session: Option<zuse_voice::Session>,
    finished: bool,
}
impl Transcriber for Native {
    fn poll(&mut self) -> Option<Event> {
        if let Some(event) = self.pending.take() {
            return Some(event);
        }
        if self.finished {
            return None;
        }
        if self.session.is_none() {
            match permission() {
                0 => return None,
                -2 => {
                    self.finished = true;
                    return Some(Event::Unavailable(
                        "Dictation requires the packaged Zuse app.".into(),
                    ));
                }
                -1 => {
                    self.finished = true;
                    return Some(Event::Denied("Allow Microphone access for Zuse in System Settings → Privacy & Security, then retry.".into()));
                }
                _ if self.origin_window == 0 || origin_window() != self.origin_window => {
                    self.finished = true;
                    return Some(Event::Cancelled);
                }
                _ => match remote_session(self.engine.clone(), self.source, self.device.clone()) {
                    Ok(s) => self.session = Some(s),
                    Err(e) => {
                        self.finished = true;
                        return Some(Event::Failed(e.to_string()));
                    }
                },
            }
        }
        self.session.as_mut()?.poll().map(|event| match event {
            zuse_voice::Event::Listening => Event::Listening,
            zuse_voice::Event::Finalizing => Event::Finalizing,
            zuse_voice::Event::Partial(t) => Event::Partial(t),
            zuse_voice::Event::Final(t) => Event::Final(t),
            zuse_voice::Event::NoAudio => Event::NoAudio,
            zuse_voice::Event::Failed(e) => Event::Failed(e),
        })
    }
    fn level(&mut self) -> f32 {
        self.session.as_ref().map_or(0.0, |s| s.take_level())
    }
    fn finish(&mut self) {
        if let Some(s) = &mut self.session {
            s.finish();
        } else {
            self.finished = true;
            self.pending = Some(Event::Final(String::new()));
        }
    }
}
/// `None` until this computer can listen; see [`setup::card`].
pub(crate) fn start(cx: &mut gpui::App) -> Option<Box<dyn Transcriber>> {
    if !sources::ready(cx) {
        return None;
    }
    let source = sources::chosen(cx)?;
    let engine = crate::computers::local_engine(cx);
    if let Some(engine) = engine.clone().filter(|_| source.on_device()) {
        // Loads the model while the person speaks.
        let warm = serde_json::json!(WarmDictation { source });
        gpui_tokio::Tokio::spawn(cx, async move {
            let _ = engine.client().call(methods::WARM_DICTATION, warm).await;
        })
        .detach();
    }
    let origin_window = origin_window();
    #[cfg(target_os = "macos")]
    if permission() == 0 {
        unsafe {
            zuse_request_microphone();
        }
    }
    Some(Box::new(Native {
        pending: None,
        origin_window,
        engine,
        source,
        device: crate::settings::current(cx).dictation_input.clone(),
        session: None,
        finished: false,
    }))
}

fn remote_session(
    engine: Option<crate::state::EngineHandle>,
    source: DictationSource,
    device: Option<String>,
) -> anyhow::Result<zuse_voice::Session> {
    let engine =
        engine.ok_or_else(|| anyhow::anyhow!("Connect to this computer to use dictation."))?;
    zuse_voice::Session::start_remote(device, move |audio, cancel| {
        use base64::Engine as _;
        use std::sync::atomic::Ordering;
        tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
            let audio = base64::engine::general_purpose::STANDARD.encode(audio);
            let (method, params) = if source == DictationSource::Codex {
                ("TranscribeDictation", serde_json::json!({ "audio": audio }))
            } else {
                (methods::DICTATE, serde_json::json!(Dictate { source, audio }))
            };
            let request = engine.client().call_scoped(method, params);
            tokio::select! {
                result = request => {
                    let result = result.map_err(|e| anyhow::anyhow!(e.to_string()))?;
                    result["text"].as_str().map(str::to_owned).ok_or_else(|| anyhow::anyhow!("Transcription returned no text."))
                }
                _ = async { while !cancel.load(Ordering::Acquire) { tokio::time::sleep(Duration::from_millis(20)).await; } } => {
                    anyhow::bail!("Dictation cancelled")
                }
            }
        })
    })
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    #[default]
    Idle,
    Requesting,
    Listening,
    Finalizing,
    NoSpeech,
    Denied(String),
    Unavailable(String),
    Failed(String),
}

impl Phase {
    pub fn active(&self) -> bool {
        matches!(self, Self::Requesting | Self::Listening | Self::Finalizing)
    }

    pub fn status(&self) -> Option<(&str, &str)> {
        Some(match self {
            Self::Idle => return None,
            Self::Requesting => ("Getting ready…", "Wait for Listening before speaking."),
            Self::Listening => ("Listening", "Press the microphone when you’re done."),
            Self::Finalizing => ("Transcribing…", "The text goes into your message."),
            Self::NoSpeech => (
                "No speech detected",
                "Check your microphone, then try again.",
            ),
            Self::Denied(message) | Self::Unavailable(message) => {
                ("Dictation unavailable", message)
            }
            Self::Failed(message) => ("Dictation stopped", message),
        })
    }
}

/// What pressing the microphone does now, whatever the live status says.
pub(crate) fn action_label(phase: &Phase, cx: &gpui::App) -> String {
    use crate::localization::message as tr;
    use zuse_i18n::messages::native as t;
    match phase {
        Phase::Requesting | Phase::Listening => tr(cx, t::dictation_stop),
        Phase::Finalizing => "Transcribing".into(),
        _ if sources::set_up(cx) => tr(cx, t::dictation_start),
        _ => tr(cx, t::set_up_dictation),
    }
}

#[derive(Default)]
pub(crate) struct Dictation {
    pub phase: Phase,
    pub generation: u64,
    range: Range<usize>,
    expected: String,
    pub has_partial: bool,
    pending_send: bool,
    finish_started: Option<Instant>,
    pub meter: Meter,
}

impl Dictation {
    pub fn begin(&mut self, content: &str, selection: Range<usize>) {
        self.cancel();
        self.phase = Phase::Requesting;
        self.range = selection;
        self.expected = content.to_owned();
        self.has_partial = false;
    }

    /// Invalidates late callbacks AND pending sends, preserving committed text.
    pub fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.phase = Phase::Idle;
        self.pending_send = false;
        self.finish_started = None;
        self.expected.clear();
        self.meter.reset();
    }

    /// Returns true only on the transition that must finish the audio stream.
    pub fn finish(&mut self, send: bool, now: Instant) -> bool {
        if !self.phase.active() {
            return false;
        }
        self.pending_send |= send;
        if self.phase == Phase::Finalizing {
            return false;
        }
        self.phase = Phase::Finalizing;
        self.finish_started = Some(now);
        self.meter.freeze(now);
        true
    }

    pub fn timed_out(&self, now: Instant) -> bool {
        self.finish_started
            .is_some_and(|at| now.duration_since(at) >= FINALIZE_TIMEOUT)
    }

    /// Empty recognition does not erase selected text or the latest partial.
    /// A changed draft cannot be overwritten, even if a caller missed cancellation.
    pub fn replace(&mut self, content: &mut String, transcript: &str) -> Option<usize> {
        if !self.phase.active() || *content != self.expected {
            self.cancel();
            return None;
        }
        if transcript.trim().is_empty() {
            return None;
        }
        let mut words = transcript.to_owned();
        if zuse_voice::need_space(&content[..self.range.start], transcript) {
            words.insert(0, ' ');
        }
        if zuse_voice::need_space(transcript, &content[self.range.end..]) {
            words.push(' ');
        }
        content.replace_range(self.range.clone(), &words);
        self.range.end = self.range.start + words.len();
        if let Some(waiting) = &mut self.finish_started {
            *waiting = Instant::now();
        }
        self.expected.clone_from(content);
        self.has_partial = true;
        Some(self.range.end)
    }

    pub fn complete(&mut self, phase: Phase) -> bool {
        let send = self.pending_send && phase == Phase::Idle;
        self.cancel();
        self.phase = phase;
        send
    }
}
