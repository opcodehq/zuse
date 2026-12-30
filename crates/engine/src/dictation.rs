//! What this engine can turn speech into text with: the computer itself, when
//! this build includes speech recognition.
use std::path::Path;
use tokio::sync::watch;
use zuse_protocol::dictation::{
    ChangeDictationModel, ChangeDictationWords, DictationOptions, DictationSource,
};

/// The recognizer runs as this same program started again. `main` hands over
/// to it before reading its arguments.
pub mod host {
    #[cfg(feature = "speech")]
    pub use zuse_speech::{requested, run_blocking};

    #[cfg(not(feature = "speech"))]
    pub fn requested() -> bool {
        false
    }
    #[cfg(not(feature = "speech"))]
    pub fn run_blocking() -> anyhow::Result<()> {
        anyhow::bail!("This build has no speech recognition.")
    }
}

#[cfg(feature = "speech")]
mod speech {
    use super::*;
    use zuse_protocol::dictation::DictationModelAction as Action;
    use zuse_speech::Speech;

    #[derive(Clone, Default)]
    pub(crate) struct OnDevice(Option<Speech>);

    impl OnDevice {
        pub fn shared(data_dir: &Path) -> Self {
            Self(
                Speech::shared(&data_dir.join("speech"))
                    .inspect_err(|error| tracing::warn!(%error, "speech recognition unavailable"))
                    .ok(),
            )
        }
        fn speech(&self) -> Result<&Speech, String> {
            self.0
                .as_ref()
                .ok_or_else(|| zuse_speech::SpeechError::Unavailable.to_string())
        }
        pub fn watch(&self) -> watch::Receiver<DictationOptions> {
            match &self.0 {
                Some(speech) => speech.watch(),
                None => watch::channel(DictationOptions::default()).1,
            }
        }
        pub async fn change(&self, change: ChangeDictationModel) -> Result<(), String> {
            let speech = self.speech()?;
            match change.action {
                Action::Download => speech.download(change.source),
                Action::Cancel => {
                    speech.cancel(change.source);
                    Ok(())
                }
                Action::Remove => speech.remove(change.source).await,
            }
            .map_err(|error| error.to_string())
        }
        pub fn change_words(&self, change: &ChangeDictationWords) -> Result<(), String> {
            let changed = self.speech()?.change_words(change);
            changed.map_err(|error| error.to_string())
        }
        /// Writes the person's words their way, whoever heard them.
        pub fn spell(&self, text: String) -> String {
            match &self.0 {
                Some(speech) => speech.spell(&text),
                None => text,
            }
        }
        pub async fn warm(&self, source: DictationSource) -> Result<(), String> {
            let warmed = self.speech()?.warm(source).await;
            warmed.map_err(|error| error.to_string())
        }
        pub async fn transcribe(
            &self,
            source: DictationSource,
            pcm: &[u8],
        ) -> Result<String, String> {
            let text = self.speech()?.transcribe(source, pcm).await;
            text.map_err(|error| error.to_string())
        }
    }
}
#[cfg(feature = "speech")]
pub(crate) use speech::OnDevice;

#[cfg(not(feature = "speech"))]
#[derive(Clone, Default)]
pub(crate) struct OnDevice;

#[cfg(not(feature = "speech"))]
impl OnDevice {
    const NONE: &str = "This computer can't dictate on its own.";

    pub fn shared(_: &Path) -> Self {
        Self
    }
    pub fn watch(&self) -> watch::Receiver<DictationOptions> {
        watch::channel(DictationOptions::default()).1
    }
    pub async fn change(&self, _: ChangeDictationModel) -> Result<(), String> {
        Err(Self::NONE.into())
    }
    pub fn change_words(&self, _: &ChangeDictationWords) -> Result<(), String> {
        Err(Self::NONE.into())
    }
    pub fn spell(&self, text: String) -> String {
        text
    }
    pub async fn warm(&self, _: DictationSource) -> Result<(), String> {
        Err(Self::NONE.into())
    }
    pub async fn transcribe(&self, _: DictationSource, _: &[u8]) -> Result<String, String> {
        Err(Self::NONE.into())
    }
}
