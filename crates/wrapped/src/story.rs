//! Several computers' years, told as one story.
use crate::{
    canvas::plain,
    cards::{Artist, Poster},
    fonts::can_write,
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
        missing: missing(&words, &request.missing),
        notes: notes(&told, &words),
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
    if can_write(&text::share_streak(&words), locale) {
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
                scope.spawn(move || {
                    Some(Card {
                        name: poster.name.into(),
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

fn missing(words: &Words, computers: &[String]) -> String {
    if computers.is_empty() {
        return String::new();
    }
    let count = computers.len() as i64;
    plain(&text::note_missing(&words.0, count, computers.join(", ")))
}

fn notes(told: &Told, words: &Words) -> Vec<String> {
    let w = &words.0;
    let mut notes = Vec::new();
    if let Some(first) = told.first_day()
        && (first.month(), first.day()) > (1, FIRST_WEEK)
    {
        notes.push(plain(&text::note_start(w, words.day(first))));
    }
    if told.worked_ms() > 0 {
        notes.push(text::note_time(w));
    }
    if told.spent().is_some() {
        notes.push(text::note_tokens(w));
    }
    notes.push(text::note_cloud(w));
    notes.push(text::share_detail(w));
    notes
}
