//! Several computers' years, told as one story.
use crate::{
    canvas::{can_write, plain},
    cards::{Artist, Poster},
    style::style,
    told::Told,
    words::Words,
};
use chrono::Datelike;
use zuse_i18n::{Locale, Localizer, messages::wrapped as text};
use zuse_protocol::{
    presentation::WEBSITE,
    wrapped::{Card, ENOUGH_TURNS, Story, StoryRequest},
};

/// A record that starts later than this in January has a beginning to mention.
const FIRST_WEEK: u32 = 7;

/// Tells `request.years` as one story, leaving out every card there is too
/// little behind.
pub fn tell(request: &StoryRequest) -> Story {
    let told = Told::of(request.year, &request.years);
    let words = Words(localizer(request.locale.as_deref()));
    let w = &words.0;
    let mut story = Story {
        title: text::title(w, request.year.to_string()),
        notes: notes(&told, &words, &request.missing),
        post: plain(&text::post(w, WEBSITE, request.year.to_string())),
        cards: Vec::new(),
    };
    if told.turns() >= ENOUGH_TURNS {
        let artist = Artist {
            words: &words,
            told: &told,
            style: style(&told, &words),
            name: text::share_name(w, request.year.to_string()),
        };
        story.cards = draw(artist.posters());
    }
    story
}

/// The language asked for, or English when this computer cannot draw it.
fn localizer(language: Option<&str>) -> Localizer {
    let locale = language.and_then(Locale::from_language).unwrap_or_default();
    let words = Localizer::new(locale);
    if can_write(locale, &text::share_streak(&words)) {
        words
    } else {
        Localizer::new(Locale::En)
    }
}

/// All at once: each one takes a moment.
fn draw(posters: Vec<Poster>) -> Vec<Card> {
    std::thread::scope(|scope| {
        let drawing: Vec<_> = posters
            .into_iter()
            .map(|poster| {
                scope.spawn(|| {
                    Some(Card {
                        name: poster.name.into(),
                        tint: format!("#{:06x}", poster.tint),
                        alt: plain(&poster.alt),
                        picture: poster.canvas.png()?,
                    })
                })
            })
            .collect();
        let drawn = drawing.into_iter();
        drawn.filter_map(|card| card.join().ok()?).collect()
    })
}

fn notes(told: &Told, words: &Words, missing: &[String]) -> Vec<String> {
    let w = &words.0;
    let mut notes = Vec::new();
    if let Some(first) = told.first_day()
        && (first.month(), first.day()) > (1, FIRST_WEEK)
    {
        notes.push(text::note_start(w, words.day(first)));
    }
    if !missing.is_empty() {
        notes.push(text::note_missing(
            w,
            missing.len() as i64,
            missing.join(", "),
        ));
    }
    notes.push(text::note_cloud(w));
    if told.worked_ms() > 0 {
        notes.push(text::note_time(w));
    }
    notes
}
