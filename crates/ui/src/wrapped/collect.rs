//! Asking every computer for its year, then one engine for the story.
use super::{Poster, Source, Told};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{Image, ImageFormat};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use zuse_i18n::Locale;
use zuse_protocol::wrapped::{STORY, Story, StoryRequest, YEAR, Year};

/// How long another computer may take. This one is always waited for: its
/// first count may have a lot to read.
const PATIENCE: Duration = Duration::from_secs(60);

/// A computer that does not answer is named in the story as missing. Only
/// when none does is there no story.
pub(super) async fn story(
    year: i32,
    sources: Arc<Vec<Source>>,
    locale: Locale,
) -> Result<Told, String> {
    let timezone = iana_time_zone::get_timezone().ok();
    let timezone = timezone.as_deref();
    let answers = sources.iter().enumerate().map(|(at, source)| async move {
        let answer = of_computer(year, source, timezone);
        if at == 0 {
            return answer.await;
        }
        tokio::time::timeout(PATIENCE, answer)
            .await
            .unwrap_or(Err(None))
    });
    let answers = futures::future::join_all(answers).await;
    let mut request = StoryRequest {
        year,
        locale: Some(locale.code().into()),
        ..StoryRequest::default()
    };
    let mut failure = None;
    for (source, answer) in sources.iter().zip(answers) {
        match answer {
            Ok(year) => request.years.push(year),
            Err(error) => {
                request.missing.push(source.label.clone());
                failure = failure.or(error);
            }
        }
    }
    let teller = sources.iter().find_map(|source| source.controller.as_ref());
    let (Some(teller), false) = (teller, request.years.is_empty()) else {
        return Err(failure.unwrap_or_default());
    };
    let story: Story = teller
        .client()
        .call_as(STORY, json!(request))
        .await
        .map_err(|error| error.to_string())?;
    let cards = story.cards.into_iter().filter_map(|card| {
        let picture = STANDARD.decode(card.picture).ok()?;
        Some(Poster {
            name: card.name,
            tint: u32::from_str_radix(card.tint.trim_start_matches('#'), 16).ok()?,
            alt: card.alt.into(),
            image: Arc::new(Image::from_bytes(ImageFormat::Png, picture)),
        })
    });
    Ok(Told {
        cards: cards.collect(),
        missing: story.missing,
        notes: story.notes,
        post: story.post,
    })
}

/// The error is absent for a computer that could not be asked or did not answer.
async fn of_computer(
    year: i32,
    source: &Source,
    timezone: Option<&str>,
) -> Result<Year, Option<String>> {
    let controller = source.controller.as_ref().ok_or(None)?;
    let params = json!({
        "year": year,
        "timezone": timezone,
        "targetDeviceId": source.device,
    });
    let answer = controller
        .client()
        .call_scoped(YEAR, params)
        .await
        .map_err(|error| Some(error.to_string()))?;
    serde_json::from_value(answer).map_err(|error| Some(error.to_string()))
}
