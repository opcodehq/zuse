//! Dictation: a recording in, its words out, and nothing stored. `Dictate`
//! listens on this computer. `TranscribeDictation` sends audio to Codex.
use super::*;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use std::future::Future;
use zuse_protocol::dictation::{
    ChangeDictationModel, ChangeDictationWords, DictationOption, DictationOptions,
    DictationReadiness, DictationSource, WarmDictation,
};

const ENDPOINT: &str = "https://chatgpt.com/backend-api/transcribe";
const MAX_BYTES: usize = 10 * 1024 * 1024;
const WAV_HEADER: usize = 44;
const CODEX_CHECK: Duration = Duration::from_secs(5);

fn recording(params: &Value) -> Result<Vec<u8>, RpcError> {
    let encoded = params["audio"]
        .as_str()
        .filter(|value| value.len() <= MAX_BYTES.div_ceil(3) * 4)
        .ok_or_else(|| RpcError::BadParams("Recording is missing or too large.".into()))?;
    let audio = STANDARD
        .decode(encoded)
        .map_err(|_| RpcError::BadParams("Invalid recording.".into()))?;
    // Accept only our bounded mono PCM16 WAV capture, up to 150 seconds.
    let valid = audio.len() >= 44
        && audio.len() <= 16_000 * 2 * 150 + 44
        && &audio[..4] == b"RIFF"
        && &audio[8..16] == b"WAVEfmt "
        && audio[16..36]
            == [
                16, 0, 0, 0, 1, 0, 1, 0, 128, 62, 0, 0, 0, 125, 0, 0, 2, 0, 16, 0,
            ]
        && &audio[36..40] == b"data"
        && u32::from_le_bytes(audio[40..44].try_into().unwrap()) as usize == audio.len() - 44
        && u32::from_le_bytes(audio[4..8].try_into().unwrap()) as usize == audio.len() - 8
        && (audio.len() - 44) % 2 == 0;
    if !valid {
        return Err(RpcError::BadParams("Invalid dictation recording.".into()));
    }
    Ok(audio)
}

fn upload(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
    account: Option<&str>,
    audio: &[u8],
) -> reqwest::RequestBuilder {
    let boundary = format!("zuse-{}", uuid::Uuid::new_v4());
    let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"recording.wav\"\r\nContent-Type: audio/wav\r\n\r\n").into_bytes();
    body.extend(audio);
    body.extend(format!("\r\n--{boundary}--\r\n").bytes());
    let request = client
        .post(endpoint)
        .bearer_auth(token)
        .header("User-Agent", "Zuse-Mobile-Voice/1")
        .header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(body);
    if let Some(account) = account {
        request.header("ChatGPT-Account-Id", account)
    } else {
        request
    }
}

fn transcript(status: reqwest::StatusCode, body: &[u8]) -> Result<String, RpcError> {
    if !status.is_success() {
        let message = match status.as_u16() {
            401 => "Codex sign-in expired. Sign in again in Settings → Agents.",
            403 => "ChatGPT blocked transcription. Your draft is safe; try again shortly.",
            429 => "Dictation is temporarily rate limited. Try again shortly.",
            _ => "ChatGPT could not transcribe this recording. Your draft is safe.",
        };
        // Provider bodies can contain credentials, HTML or audio; never forward them.
        return Err(RpcError::Failed(message.into()));
    }
    let value: Value = serde_json::from_slice(body)
        .map_err(|_| RpcError::Failed("Transcription returned an invalid response.".into()))?;
    value["text"]
        .as_str()
        .or_else(|| value["transcript"].as_str())
        .map(|text| text.trim().to_owned())
        .ok_or_else(|| RpcError::Failed("Transcription returned no text.".into()))
}

/// Uploads with the cached account. A cached token may have been revoked
/// since it was fetched, so a rejection fetches a fresh one and retries once.
async fn upload_with_retry<A, S>(
    auth: impl Fn(Option<String>) -> A,
    send: impl Fn(String, Option<String>) -> S,
) -> Result<(reqwest::StatusCode, Vec<u8>), RpcError>
where
    A: Future<Output = Result<(String, Option<String>), RpcError>>,
    S: Future<Output = Result<(reqwest::StatusCode, Vec<u8>), RpcError>>,
{
    let (token, account) = auth(None).await?;
    let response = send(token.clone(), account).await?;
    if response.0 != reqwest::StatusCode::UNAUTHORIZED {
        return Ok(response);
    }
    let (token, account) = auth(Some(token)).await?;
    send(token, account).await
}

impl EngineRpc {
    async fn dictation_account(
        &self,
        rejected: Option<String>,
    ) -> Result<(String, Option<String>), RpcError> {
        self.agent_accounts
            .dictation_auth(rejected.as_deref())
            .await
            .map_err(|error| RpcError::Failed(error.to_string()))
    }

    /// Confirms the account before recording starts, so the first phrase
    /// uploads without waiting for a refresh.
    pub(super) async fn prepare_dictation(&self) -> Result<RpcReply, RpcError> {
        self.dictation_account(None).await?;
        RpcReply::value(&json!({"ready":true}))
    }

    pub(super) async fn transcribe_dictation(&self, params: Value) -> Result<RpcReply, RpcError> {
        let audio = recording(&params)?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| RpcError::Failed("Transcription is unavailable.".into()))?;
        let (status, body) = upload_with_retry(
            |rejected| self.dictation_account(rejected),
            |token, account| {
                let request = upload(&client, ENDPOINT, &token, account.as_deref(), &audio);
                receive(request)
            },
        )
        .await?;
        // The words stay here: Codex gets the audio alone.
        let text = self.on_device_speech.spell(transcript(status, &body)?);
        RpcReply::value(&json!({"text":text}))
    }

    /// Everything here but the Codex entry in the list stays on this computer.
    pub(super) async fn dictation(
        &self,
        method: &str,
        params: Value,
    ) -> Result<RpcReply, RpcError> {
        match method {
            methods::WATCH_DICTATION => {
                let accounts = self.agent_accounts.clone();
                let codex = move || accounts.codex_can_dictate();
                let options = options(self.on_device_speech.watch(), codex);
                return Ok(RpcReply::Stream(options.boxed()));
            }
            methods::CHANGE_DICTATION_MODEL => {
                let change: ChangeDictationModel = parse_params(params)?;
                self.on_device_speech
                    .change(change)
                    .await
                    .map_err(RpcError::Failed)?;
            }
            methods::CHANGE_DICTATION_WORDS => {
                let change: ChangeDictationWords = parse_params(params)?;
                self.on_device_speech
                    .change_words(&change)
                    .map_err(RpcError::Failed)?;
            }
            methods::WARM_DICTATION => {
                let WarmDictation { source } = parse_params(params)?;
                self.on_device_speech
                    .warm(source)
                    .await
                    .map_err(RpcError::Failed)?;
            }
            _ => {
                let source = DictationSource::deserialize(&params["source"])
                    .map_err(|error| RpcError::BadParams(error.to_string()))?;
                let audio = recording(&params)?;
                let text = self
                    .on_device_speech
                    .transcribe(source, &audio[WAV_HEADER..])
                    .await
                    .map_err(RpcError::Failed)?;
                return RpcReply::value(&json!({"text":text}));
            }
        }
        RpcReply::value(&json!({"ok":true}))
    }
}

/// What this computer can dictate with now, then every change to it.
fn options(
    on_device: watch::Receiver<DictationOptions>,
    codex: impl Fn() -> bool + Send + 'static,
) -> impl futures::Stream<Item = Value> + Send {
    futures::stream::unfold(
        (on_device, codex, None),
        |(mut on_device, codex, sent)| async move {
            loop {
                let mut options = on_device.borrow_and_update().clone();
                if codex() {
                    options.options.push(DictationOption {
                        source: DictationSource::Codex,
                        readiness: DictationReadiness::Ready,
                        size: None,
                    });
                }
                if sent.as_ref() != Some(&options) {
                    return Some((json!(options), (on_device, codex, Some(options))));
                }
                // Codex keeps its sign-in in a file that it may change itself.
                let check = tokio::time::sleep(CODEX_CHECK);
                tokio::select! {
                    Ok(()) = on_device.changed() => {}
                    () = check => {}
                }
            }
        },
    )
}

async fn receive(
    request: reqwest::RequestBuilder,
) -> Result<(reqwest::StatusCode, Vec<u8>), RpcError> {
    let mut response = request.send().await.map_err(|_| {
        RpcError::Failed("Transcription could not connect. Your draft is safe.".into())
    })?;
    let status = response.status();
    // Responses should only be a short transcript, not an unbounded download.
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| RpcError::Failed("Transcription was interrupted.".into()))?
    {
        if body.len() + chunk.len() > 1024 * 1024 {
            return Err(RpcError::Failed(
                "Transcription response is too large.".into(),
            ));
        }
        body.extend(chunk);
    }
    Ok((status, body))
}

#[cfg(test)]
#[path = "dictation_tests.rs"]
mod tests;
