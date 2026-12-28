use super::*;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use std::collections::HashMap;
use zuse_i18n::Locale;
use zuse_protocol::{
    interns::InternAvatar,
    pull_request_links::{ClaimSource, OwnedPullRequest},
    wrapped::*,
};
use zuse_usage::{
    Data,
    turns::{OpenedPullRequest, Turn},
};

fn at(time: &str) -> DateTime<Utc> {
    time.parse().unwrap()
}

fn turn(chat: &str, started: &str, minutes: i64) -> Turn {
    Turn {
        chat_id: chat.into(),
        harness: "claude-code".into(),
        model: "claude-test-1[1m]".into(),
        started_at: at(started),
        worked: TimeDelta::minutes(minutes),
    }
}

fn read(data: &Data, owned: &[OwnedPullRequest], timezone: &str) -> Year {
    let sources = Sources {
        data,
        agents: &HashMap::from([("claude-code".into(), "Claude Code".into())]),
        intern_chats: &HashMap::from([("b".into(), "scout".into())]),
        interns: &[],
        pull_requests: owned,
    };
    let request = YearRequest {
        year: 2026,
        timezone: Some(timezone.into()),
    };
    year(&request, sources).unwrap()
}

#[test]
fn a_turn_belongs_to_the_day_it_started_where_the_reader_is() {
    let data = Data {
        turns: vec![
            turn("a", "2025-12-31T23:30:00Z", 5),
            turn("a", "2026-05-04T10:00:00Z", 90),
            turn("b", "2026-05-04T22:30:00Z", 20),
            turn("b", "2026-12-31T23:30:00Z", 7),
        ],
        ..Data::default()
    };
    let london = read(&data, &[], "Europe/London");
    let berlin = read(&data, &[], "Europe/Berlin");
    let days = |year: &Year| -> Vec<_> {
        year.days
            .iter()
            .map(|(date, day)| (date.to_string(), day.turns))
            .collect()
    };
    assert_eq!(
        days(&london),
        [("2026-05-04".into(), 2), ("2026-12-31".into(), 1)]
    );
    assert_eq!(
        days(&berlin),
        [
            ("2026-01-01".into(), 1),
            ("2026-05-04".into(), 1),
            ("2026-05-05".into(), 1)
        ]
    );
    assert_eq!((berlin.hours[0], berlin.hours[12]), (2, 1));
    assert_eq!(berlin.chats, 2);
    assert_eq!(berlin.models["Claude Test 1"], 3);
    assert_eq!(berlin.agents["Claude Code"], 3);
    assert_eq!(berlin.longest.unwrap().worked_ms, 90 * 60_000);
    assert_eq!(
        (berlin.interns[0].id.as_str(), berlin.interns[0].turns),
        ("scout", 1)
    );
}

#[test]
fn an_unknown_timezone_is_refused() {
    let request = YearRequest {
        year: 2026,
        timezone: Some("Mars/Base".into()),
    };
    let sources = Sources {
        data: &Data::default(),
        agents: &HashMap::new(),
        intern_chats: &HashMap::new(),
        interns: &[],
        pull_requests: &[],
    };
    assert!(year(&request, sources).is_err());
}

#[test]
fn a_pull_request_counts_once_and_merged_only_when_every_end_is_known() {
    let owned = |number, state: &str, claimed_by| OwnedPullRequest {
        chat_key: "chat:a".into(),
        repository: "Acme/Shop".into(),
        number,
        url: String::new(),
        title: String::new(),
        state: state.into(),
        draft: false,
        head_ref: None,
        claimed_by,
        claimed_at: at("2026-06-01T00:00:00Z").timestamp_millis(),
        checks: None,
        policy: Default::default(),
        workspace_id: None,
    };
    let opened = |number| OpenedPullRequest {
        chat_id: "a".into(),
        repository: "acme/shop".into(),
        number,
        opened_at: at("2026-06-01T00:00:00Z"),
    };
    let mut data = Data {
        pull_requests: vec![opened(1), opened(1), opened(2)],
        ..Data::default()
    };
    let known = [
        owned(1, "merged", ClaimSource::Created),
        owned(2, "open", ClaimSource::Created),
        owned(3, "merged", ClaimSource::Created),
        // Pushed to, not opened here.
        owned(4, "merged", ClaimSource::Pushed),
    ];
    let counted = read(&data, &known, "UTC").pull_requests;
    assert_eq!((counted.opened, counted.merged), (3, Some(2)));
    data.pull_requests.push(opened(9));
    let counted = read(&data, &known, "UTC").pull_requests;
    assert_eq!((counted.opened, counted.merged), (4, None));
}

fn day(month: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, month, day).unwrap()
}

/// `turns` a day of half an hour each on `count` days in a row, all at 2 PM.
fn busy(from: NaiveDate, count: u64, turns: u32) -> Year {
    let mut year = Year {
        chats: count as u32,
        ..Year::default()
    };
    for offset in 0..count {
        year.days.insert(
            from + chrono::Days::new(offset),
            Day {
                turns,
                worked_ms: u64::from(turns) * 30 * 60_000,
            },
        );
    }
    year.hours[14] = count as u32 * turns;
    year.models
        .insert("Claude Test 1".into(), count as u32 * turns);
    year
}

fn story(years: Vec<Year>, missing: &[&str]) -> Story {
    tell(&StoryRequest {
        year: 2026,
        years,
        missing: missing.iter().map(|name| (*name).into()).collect(),
        locale: None,
    })
}

fn names(story: &Story) -> Vec<&str> {
    story.cards.iter().map(|card| card.name.as_str()).collect()
}

/// What the card called `name` says.
fn says<'a>(story: &'a Story, name: &str) -> &'a str {
    let card = story.cards.iter().find(|card| card.name == name);
    &card
        .unwrap_or_else(|| panic!("{name} in {:?}", names(story)))
        .alt
}

#[test]
fn computers_are_added_up_and_every_gap_is_said() {
    let mut laptop = busy(day(3, 2), 6, 3);
    laptop.pull_requests = PullRequests {
        opened: 4,
        merged: Some(3),
    };
    let mut desktop = busy(day(3, 8), 4, 5);
    desktop.pull_requests = PullRequests {
        opened: 2,
        merged: None,
    };
    let story = story(vec![laptop, desktop], &["Studio"]);

    assert!(says(&story, "turns").contains("38 turns"));
    assert!(says(&story, "hours").contains("19 hours"));
    // The two computers were busy on days that follow each other.
    assert!(says(&story, "streak").contains("10 days"));
    assert!(says(&story, "busiest-hour").contains("2 PM"));
    assert!(says(&story, "busiest-day").contains("March 8"));
    assert_eq!(
        says(&story, "pull-requests"),
        "Your agents opened 6 pull requests",
        "one computer cannot say how they ended"
    );
    assert!(story.notes[0].contains("March 2"), "{:?}", story.notes);
    assert!(story.missing.contains("Studio"), "{}", story.missing);
}

#[test]
fn a_card_with_too_little_behind_it_is_left_out() {
    let quiet = story(vec![busy(day(1, 2), 4, 1)], &[]);
    assert!(quiet.cards.is_empty());

    let short = story(vec![busy(day(1, 2), 2, 15)], &[]);
    assert_eq!(
        names(&short),
        ["year", "turns", "hours", "models", "agent-style", "summary"]
    );
    assert!(!short.notes.iter().any(|note| note.contains("first day")));
}

fn scout(turns: u32, name: Option<&str>) -> InternYear {
    InternYear {
        id: "scout".into(),
        face: name.map(|name| InternFace {
            name: name.into(),
            avatar: InternAvatar {
                mascot: "hex".into(),
                color: "teal".into(),
            },
            image: None,
        }),
        turns,
        worked_ms: 60 * 60_000,
    }
}

#[test]
fn an_interns_face_comes_from_its_home_and_its_work_from_everywhere() {
    let mut laptop = busy(day(1, 2), 10, 2);
    laptop.interns = vec![scout(4, None)];
    let mut desktop = busy(day(1, 2), 10, 2);
    desktop.interns = vec![scout(6, Some("Scout"))];
    let both = story(vec![laptop.clone(), desktop], &[]);
    assert!(says(&both, "interns").ends_with("Scout 10 turns"));
    // Its home is away: there is work, but nobody to show for it.
    let away = story(vec![laptop, busy(day(1, 2), 10, 2)], &[]);
    assert!(!names(&away).contains(&"interns"));
}

#[test]
fn the_agent_style_is_what_stands_out_most() {
    let style = |year: Year| says(&story(vec![year], &[]), "agent-style").to_owned();
    let mut plain = busy(day(3, 2), 5, 8);
    plain.models = ["A", "B"].map(|name| (name.into(), 20)).into();
    assert!(style(plain.clone()).contains("All-rounder"));

    let mut night = plain.clone();
    night.hours = [0; 24];
    (night.hours[23], night.hours[15]) = (30, 10);
    assert!(style(night.clone()).contains("75% of all turns started between 10 PM"));

    // Twice what it takes is as good as it gets, and then the rarer one wins.
    night.pull_requests.opened = 5000;
    assert!(style(night).contains("Night owl"));
    plain.pull_requests.opened = 120;
    assert!(style(plain).contains("120 pull requests"));
}

#[test]
fn every_language_tells_the_same_cards() {
    let mut year = busy(day(1, 2), 30, 4);
    year.interns = vec![scout(40, Some("Scout"))];
    year.pull_requests.opened = 9;
    year.longest = Some(LongestTurn {
        worked_ms: 95 * 60_000,
        day: day(1, 5),
        model: Some("Claude Test 1".into()),
    });
    for locale in Locale::ALL {
        let story = tell(&StoryRequest {
            year: 2026,
            years: vec![year.clone()],
            missing: vec!["Studio".into()],
            locale: Some(locale.code().into()),
        });
        assert_eq!(story.cards.len(), 12, "{}", locale.code());
        assert!(story.post.contains("https://www.zuse.sh"));
        for card in &story.cards {
            assert!(card.picture.starts_with("iVBOR"), "{card:?}");
            assert!(card.tint.starts_with('#') && card.tint.len() == 7);
            // Nothing about the computers reaches what people share.
            assert!(!card.alt.contains("Studio"), "{}", card.alt);
        }
        assert!(says(&story, "summary").contains("60"));
    }
}

#[test]
fn no_letter_becomes_a_box() {
    let mut year = busy(day(1, 2), 30, 4);
    let names = ["さくら\u{3000}3", "Αλέξης", "👩‍💻 Dev", "प्रिया QA"];
    let interns = names.iter().enumerate().map(|(at, name)| InternYear {
        id: at.to_string(),
        ..scout(20, Some(name))
    });
    year.interns = interns.collect();
    let told = told::Told::of(2026, &[year]);
    for locale in Locale::ALL {
        let words = words::Words(zuse_i18n::Localizer::new(locale));
        let artist = cards::Artist {
            words: &words,
            told: &told,
            style: style::style(&told, &words),
            name: "Zuse".into(),
        };
        for poster in artist.posters() {
            let boxes = poster.canvas.boxes();
            assert_eq!(boxes, 0, "{} in {}", poster.name, locale.code());
        }
    }
}

#[test]
fn a_huge_year_still_fits_and_stays_small_enough_to_send() {
    let mut year = busy(day(1, 1), 365, 900);
    year.interns = (0..9)
        .map(|at| InternYear {
            id: at.to_string(),
            ..scout(30_000 + at, Some("Bartholomew the Third"))
        })
        .collect();
    year.models = (0..12)
        .map(|at| (format!("A model with quite a long name {at}"), 20_000 + at))
        .collect();
    let story = story(vec![year], &[]);
    assert!(says(&story, "turns").contains("328,500 turns"));
    // Managed computers answer in messages of up to 2 MiB.
    let size = serde_json::to_string(&story).unwrap().len();
    assert!(size < 1_800_000, "{size}");
}
