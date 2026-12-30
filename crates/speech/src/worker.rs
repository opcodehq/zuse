//! The running recognizer process, seen from the engine.
use crate::SpeechError;
use crate::host::{Answer, FLAG, Phrase, Recognizer};
use std::path::Path;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// Dropping it ends the process, and with it whatever it was doing.
pub(crate) struct Worker {
    child: Child,
    input: ChildStdin,
    answers: Lines<BufReader<ChildStdout>>,
    recognizer: Recognizer,
}

impl Worker {
    /// Returns once the model is loaded and can take a phrase.
    pub async fn start(program: &Path, recognizer: Recognizer) -> Result<Self, SpeechError> {
        let mut command = Command::new(program);
        command
            .arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = command.spawn().map_err(|_| SpeechError::Stopped)?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(SpeechError::Stopped);
        };
        let mut worker = Self {
            child,
            input,
            answers: BufReader::new(output).lines(),
            recognizer,
        };
        let mut line = serde_json::to_vec(&worker.recognizer).map_err(|_| SpeechError::Stopped)?;
        line.push(b'\n');
        worker.write(&line).await?;
        match worker.answer().await? {
            Answer::Ready => Ok(worker),
            _ => Err(SpeechError::Stopped),
        }
    }

    pub fn runs(&self, recognizer: &Recognizer) -> bool {
        self.recognizer == *recognizer
    }

    pub async fn transcribe(&mut self, pcm: &[u8]) -> Result<String, SpeechError> {
        let mut line =
            serde_json::to_vec(&Phrase { bytes: pcm.len() }).map_err(|_| SpeechError::Stopped)?;
        line.push(b'\n');
        self.write(&line).await?;
        self.write(pcm).await?;
        match self.answer().await? {
            Answer::Text(text) => Ok(text),
            _ => Err(SpeechError::Stopped),
        }
    }

    /// Waits for the process to be gone, so its model file can be deleted.
    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), SpeechError> {
        self.input
            .write_all(bytes)
            .await
            .map_err(|_| SpeechError::Stopped)
    }

    async fn answer(&mut self) -> Result<Answer, SpeechError> {
        let line = self
            .answers
            .next_line()
            .await
            .ok()
            .flatten()
            .ok_or(SpeechError::Stopped)?;
        match serde_json::from_str(&line).map_err(|_| SpeechError::Stopped)? {
            Answer::Failed(reason) => {
                // The recognizer's own words about itself, never what was said.
                tracing::warn!(reason, "speech recognizer failed");
                Err(SpeechError::Failed)
            }
            answer => Ok(answer),
        }
    }
}
