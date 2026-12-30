//! The recognizer's own process. Inference is native code that can take a
//! gigabyte of memory, so it never runs inside the app: a crash costs one
//! phrase, cancelling is ending the process, and an idle model leaves memory
//! with it. Audio arrives over stdin and text leaves over stdout. Nothing is
//! written to disk or logged.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;

pub(crate) const FLAG: &str = "--zuse-speech-host";
pub(crate) const RATE: usize = 16_000;
/// A phrase is at most 150 seconds of 16 kHz PCM16.
pub(crate) const MAX_AUDIO: usize = RATE * 2 * 150;

/// The first line the parent sends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Recognizer {
    Model {
        file: PathBuf,
        threads: usize,
        /// The person's own words, to expect.
        words: Vec<String>,
    },
    /// The system's recognizer, listening for this language.
    System { locale: String, words: Vec<String> },
}

/// Announces the PCM16 bytes that follow it on stdin.
#[derive(Serialize, Deserialize)]
pub(crate) struct Phrase {
    pub bytes: usize,
}

/// One line per answer: first that the recognizer is ready, then each phrase.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Answer {
    Ready,
    Text(String),
    Failed(String),
}

/// Whether this process was started as the recognizer. Check it first in
/// `main`, before anything reads the arguments.
pub fn requested() -> bool {
    std::env::args_os().nth(1).is_some_and(|arg| arg == FLAG)
}

pub fn run_blocking() -> Result<()> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut answer = |answer: Answer| -> Result<()> {
        serde_json::to_writer(&mut output, &answer)?;
        output.write_all(b"\n")?;
        Ok(output.flush()?)
    };
    let Some(recognizer) = line::<Recognizer>(&mut input)? else {
        return Ok(());
    };
    let mut recognize = match open(recognizer) {
        Ok(recognize) => recognize,
        Err(error) => return answer(Answer::Failed(error.to_string())),
    };
    answer(Answer::Ready)?;
    while let Some(phrase) = line::<Phrase>(&mut input)? {
        anyhow::ensure!(phrase.bytes <= MAX_AUDIO, "The recording is too long.");
        let mut audio = vec![0; phrase.bytes];
        input.read_exact(&mut audio)?;
        let samples: Vec<f32> = audio
            .as_chunks()
            .0
            .iter()
            .map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32_768.0)
            .collect();
        answer(match recognize(&samples) {
            Ok(text) => Answer::Text(text),
            Err(error) => Answer::Failed(error.to_string()),
        })?;
    }
    Ok(())
}

/// `None` once the parent closes the pipe.
fn line<T: serde::de::DeserializeOwned>(input: &mut impl BufRead) -> Result<Option<T>> {
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    serde_json::from_str(&line)
        .map(Some)
        .context("Invalid speech request")
}

pub(crate) type Recognize = Box<dyn FnMut(&[f32]) -> Result<String>>;

fn open(recognizer: Recognizer) -> Result<Recognize> {
    match recognizer {
        Recognizer::Model {
            file,
            threads,
            words,
        } => open_model(&file, threads, words),
        Recognizer::System { locale, words } => crate::apple::open(&locale, words),
    }
}

fn open_model(file: &std::path::Path, threads: usize, words: Vec<String>) -> Result<Recognize> {
    use transcribe_cpp::{Feature, Model, RunOptions, SessionOptions, TimestampKind};
    anyhow::ensure!(supported_processor(), "This processor is too old.");
    transcribe_cpp::disable_logging();
    let model = Model::load(file)?;
    let mut session = model.session_with(&SessionOptions {
        n_threads: i32::try_from(threads)?,
        ..Default::default()
    })?;
    let knows_words = model.supports(Feature::Vocabulary);
    let options = RunOptions {
        timestamps: TimestampKind::None,
        vocabulary: if knows_words {
            crate::vocabulary::hints(words).collect()
        } else {
            Vec::new()
        },
        ..Default::default()
    };
    Ok(Box::new(move |samples| {
        Ok(session.run(samples, &options)?.text)
    }))
}

/// The speech engine is compiled for processors with AVX2, which Intel and
/// AMD have shipped since 2013 and 2015.
pub(crate) fn supported_processor() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2")
            && std::arch::is_x86_feature_detected!("fma")
            && std::arch::is_x86_feature_detected!("f16c")
            && std::arch::is_x86_feature_detected!("bmi2")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        true
    }
}
