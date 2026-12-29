//! Turning a recording into text for the message box. `Dictate` only ever
//! listens on the computer: sending audio to Codex is a method of its own, so
//! no engine, old or new, can mistake one for the other.
use serde::{Deserialize, Deserializer, Serialize};

/// Who turns speech into text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DictationSource {
    /// The computer's own speech recognition.
    System,
    /// Zuse's speech model, on the computer.
    Local,
    /// A slower model that knows many more languages, on the computer.
    LocalMultilingual,
    /// The computer's Codex sign-in: audio goes to OpenAI, through
    /// `TranscribeDictation`.
    Codex,
    /// One a newer engine offers and this client can't describe.
    #[serde(other)]
    Unknown,
}

impl DictationSource {
    /// Audio is heard on the computer and goes nowhere else.
    pub fn on_device(self) -> bool {
        matches!(self, Self::System | Self::Local | Self::LocalMultilingual)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DownloadProblem {
    /// The connection failed or dropped.
    Connection,
    DiskFull,
    /// The file is not the one Zuse expects.
    Checksum,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum DictationReadiness {
    Ready,
    NeedsDownload,
    /// `received` is absent when the system downloads its own model.
    Downloading {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        received: Option<u64>,
    },
    Checking,
    Failed {
        problem: DownloadProblem,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationOption {
    pub source: DictationSource,
    pub readiness: DictationReadiness,
    /// Bytes to download, and then on disk. Absent when there is no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// What the computer can dictate with now, best first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictationOptions {
    #[serde(deserialize_with = "crate::skew::known_items")]
    pub options: Vec<DictationOption>,
    /// The person's own words, newest first. Absent where none can be kept.
    #[serde(
        default,
        deserialize_with = "known_words",
        skip_serializing_if = "Option::is_none"
    )]
    pub words: Option<Vec<DictationWord>>,
}

fn known_words<'de, D: Deserializer<'de>>(
    words: D,
) -> Result<Option<Vec<DictationWord>>, D::Error> {
    crate::skew::known_items(words).map(Some)
}

/// A name or term dictation should get right.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictationWord {
    /// How to write it.
    pub write: String,
    /// What comes out instead, when that sounds different from `write`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heard: Vec<String>,
}

impl DictationOptions {
    pub fn get(&self, source: DictationSource) -> Option<&DictationOption> {
        self.options.iter().find(|option| option.source == source)
    }
    /// What a person who has not chosen dictates with: the computer itself.
    pub fn preferred(&self) -> Option<&DictationOption> {
        self.options.iter().find(|option| option.source.on_device())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DictationModelAction {
    Download,
    Cancel,
    Remove,
}

/// Params of `ChangeDictationModel`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ChangeDictationModel {
    pub source: DictationSource,
    pub action: DictationModelAction,
}

/// Params of `ChangeDictationWords`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeDictationWords {
    /// Adds a word, or replaces what is known about it.
    Save(DictationWord),
    /// Forgets the word written this way.
    Remove(String),
}

/// Params of `WarmDictation`: get ready, someone is about to speak.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct WarmDictation {
    pub source: DictationSource,
}

/// Params of `Dictate`, which takes an on-device source: a mono 16 kHz PCM16 WAV of up to 150 seconds, in base64.
#[derive(Clone, Serialize, Deserialize)]
pub struct Dictate {
    pub source: DictationSource,
    pub audio: String,
}
