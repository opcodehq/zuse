//! The speech models Zuse offers, pinned to exact files.
use zuse_protocol::dictation::DictationSource;

#[derive(Debug, Clone)]
pub(crate) struct Model {
    pub source: DictationSource,
    pub file: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Each is converted for the speech engine from the original weights: Cohere
/// Transcribe 2.0 Nano (Apache-2.0) and Whisper large v3 turbo (MIT).
pub(crate) fn models() -> Vec<Model> {
    vec![
        model(
            DictationSource::Local,
            "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q4_K_M.gguf",
            334_728_224,
            "96685bb54510d43e6cd7c729d02931a232466721cc4de3cec5d5d4f3438bcf81",
        ),
        model(
            DictationSource::LocalMultilingual,
            "https://huggingface.co/handy-computer/whisper-large-v3-turbo-gguf/resolve/18ada752005f5fddef499256f9a458d0b37a203a/whisper-large-v3-turbo-Q5_K_M.gguf",
            619_628_096,
            "06fc9923c09fb3ae878ea12c34d1be3ed18fad039ab14b4b045c7b6c40af56b2",
        ),
    ]
}

fn model(source: DictationSource, url: &str, size: u64, sha256: &str) -> Model {
    Model {
        source,
        file: url.rsplit('/').next().unwrap_or(url).to_owned(),
        url: url.to_owned(),
        size,
        sha256: sha256.to_owned(),
    }
}
