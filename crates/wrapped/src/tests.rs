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

fn card(story: &Story, kind: CardKind) -> &Card {
    story.cards.iter().find(|card| card.kind == kind).unwrap()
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

    let turns = card(&story, CardKind::Turns);
    assert_eq!(
        (turns.figure.as_str(), turns.unit.as_str()),
        ("38", "turns")
    );
    assert_eq!(card(&story, CardKind::Time).figure, "19");
    // The two computers were busy on days that follow each other.
    assert_eq!(card(&story, CardKind::Streak).figure, "10");
    assert_eq!(card(&story, CardKind::TimeOfDay).figure, "2 PM");
    assert_eq!(card(&story, CardKind::BusiestDay).figure, "March 8");
    let pull_requests = card(&story, CardKind::PullRequests);
    assert_eq!(pull_requests.figure, "6");
    assert_eq!(
        pull_requests.detail, "",
        "one computer cannot say how they ended"
    );
    assert!(story.notes[0].contains("March 2"), "{:?}", story.notes);
    assert!(story.notes[1].contains("Studio"), "{:?}", story.notes);
}

#[test]
fn a_card_with_too_little_behind_it_is_left_out() {
    let quiet = story(vec![busy(day(1, 2), 4, 1)], &[]);
    assert!(quiet.cards.is_empty() && quiet.picture.is_none());

    let short = story(vec![busy(day(1, 2), 2, 15)], &[]);
    let kinds: Vec<_> = short.cards.iter().map(|card| card.kind).collect();
    assert_eq!(
        kinds,
        [
            CardKind::Opening,
            CardKind::Turns,
            CardKind::Time,
            CardKind::Models
        ]
    );
    assert!(!short.notes.iter().any(|note| note.contains("first day")));
}

#[test]
fn an_interns_face_comes_from_its_home_and_its_work_from_everywhere() {
    let intern = |turns, name: Option<&str>| InternYear {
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
    };
    let mut laptop = busy(day(1, 2), 10, 2);
    laptop.interns = vec![intern(4, None)];
    let mut desktop = busy(day(1, 2), 10, 2);
    desktop.interns = vec![intern(6, Some("Scout"))];
    let story = story(vec![laptop, desktop], &[]);
    let card = card(&story, CardKind::Interns);
    assert_eq!(card.figure, "10");
    let Some(Chart::Interns { rows }) = &card.chart else {
        panic!("{card:?}");
    };
    assert_eq!(
        (rows[0].face.name.as_str(), rows[0].value.as_str()),
        ("Scout", "10")
    );
}

#[test]
fn the_picture_is_drawn_and_described_in_every_language() {
    for locale in Locale::ALL {
        let story = tell(&StoryRequest {
            year: 2026,
            years: vec![busy(day(1, 2), 30, 4)],
            missing: vec!["Studio".into()],
            locale: Some(locale.code().into()),
        });
        let png = story.picture.expect("a picture");
        assert!(png.starts_with("iVBOR"), "{}", locale.code());
        assert!(story.picture_alt.contains("Zuse Wrapped"));
        assert!(story.picture_alt.contains("60"));
        // Nothing about the computers reaches what people share.
        assert!(!story.picture_alt.contains("Studio"));
    }
}
