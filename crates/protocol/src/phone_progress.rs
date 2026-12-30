//! Running chats on a phone's lock screen and Home Screen while Zuse is
//! closed on it.
//!
//! A computer reports the state of its chats to the account's server, which
//! already knows the state of cloud chats. The server merges both into one
//! [`Picture`] and pushes it to the account's phones.
//!
//! A phone shows a chat's title, its state and how far the run has come
//! ([`Run`]). Words of chats on a person's own computers never reach the
//! server readable. The phone gives each computer it connects to a key
//! ([`FollowPhone`]), and the computer seals the words ([`Texts`]) with it.
use crate::{
    Session, TodoItem, TodoStatus, ToolCall,
    view::{Indicator, effective_indicator},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A finished or failed run stays in the picture this long.
pub const RESULT_MS: i64 = 10 * 60_000;
/// A computer with live chats reports at least this often.
pub const HEARTBEAT_MS: i64 = 60_000;
/// Chats of a computer that has not reported for this long are dropped: it
/// slept, lost its connection or closed.
pub const LOST_MS: i64 = 150_000;
/// Phones stop calling work running this long after the last push.
pub const STALE_MS: i64 = 10 * 60_000;
/// Chats a picture names. The rest are only counted.
pub const ROWS: usize = 3;
/// Most chats one computer reports, and characters of a title.
pub const MAX_CHATS: usize = 50;
pub const MAX_TITLE: usize = 80;
/// Steps of a plan a phone lists, and characters of one. Apple takes no push
/// over 4 KB.
pub const STEPS: usize = 5;
pub const MAX_STEP: usize = 40;
/// The numbers of a run go out at most this often.
pub const RUN_EVERY_MS: i64 = 15_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProgressState {
    /// Needs the person: a question, a plan or a permission.
    Waiting,
    Failed,
    Working,
    Done,
}

impl ProgressState {
    /// Whether the run is still going.
    pub fn live(self) -> bool {
        matches!(self, Self::Waiting | Self::Working)
    }

    /// The state of a chat and since when, or `None` when there is nothing to
    /// show: idle, stopped by the person, finished a while ago, or finished
    /// by itself without anyone waiting for it (the rule of notifications).
    pub fn of(session: &Session, now: DateTime<Utc>) -> Option<(Self, DateTime<Utc>)> {
        let recent = |at: DateTime<Utc>| (now - at).num_milliseconds() < RESULT_MS;
        match effective_indicator(Some(session), now) {
            Indicator::Working => Some((
                Self::Working,
                session.started_at.unwrap_or(session.updated_at),
            )),
            Indicator::AwaitingInput => Some((
                Self::Waiting,
                session.last_urgent_at.unwrap_or(session.updated_at),
            )),
            Indicator::Errored => {
                let at = session.last_urgent_at.unwrap_or(session.updated_at);
                recent(at).then_some((Self::Failed, at))
            }
            Indicator::None => session
                .last_completed_turn_at
                .filter(|at| !session.last_completed_turn_automatic && recent(*at))
                .map(|at| (Self::Done, at)),
        }
    }
}

/// What an agent is at, for a run without a plan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Doing {
    #[default]
    Thinking,
    Reading,
    Editing,
    Running,
    Searching,
    Browsing,
    /// A tool, or something a newer computer does.
    #[serde(other)]
    Working,
}

impl From<&ToolCall> for Doing {
    fn from(call: &ToolCall) -> Self {
        match call {
            ToolCall::Exec { .. } => Self::Running,
            ToolCall::ReadFile { .. } => Self::Reading,
            ToolCall::WriteFile { .. }
            | ToolCall::EditFile { .. }
            | ToolCall::ApplyPatch { .. } => Self::Editing,
            ToolCall::Search { .. } | ToolCall::Glob { .. } => Self::Searching,
            ToolCall::WebFetch { .. } | ToolCall::WebSearch { .. } => Self::Browsing,
            ToolCall::Todo { .. } | ToolCall::Mcp { .. } | ToolCall::Unknown { .. } => {
                Self::Working
            }
        }
    }
}

/// How far a run has come, in numbers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    /// When it began, epoch milliseconds.
    pub began: i64,
    /// The agent, as [`crate::HarnessId`] writes it.
    pub agent: String,
    pub doing: Doing,
    /// Steps of the agent's plan, and how many it ticked off. Without a plan
    /// both are 0.
    pub steps: u32,
    pub done: u32,
    /// The place in the plan of the first step in [`Texts::steps`].
    pub first: u32,
    pub added: u32,
    pub removed: u32,
    pub files: u32,
}

/// A run with the names of its steps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NamedRun {
    #[serde(flatten)]
    pub run: Run,
    /// Of at most [`STEPS`], around the one the agent is at.
    pub step_names: Vec<String>,
}

impl NamedRun {
    /// Takes over the agent's plan. Finished steps come first, then the one
    /// it is at: a phone fills up from the start.
    pub fn plan(&mut self, items: &[TodoItem]) {
        let mut items: Vec<&TodoItem> = items.iter().collect();
        items.sort_by_key(|item| match item.status() {
            TodoStatus::Completed => 0,
            TodoStatus::InProgress => 1,
            TodoStatus::Pending => 2,
        });
        let done = items.iter().filter(|item| item.done).count();
        let first = done
            .saturating_sub(STEPS / 2)
            .min(items.len().saturating_sub(STEPS));
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        self.run.steps = count(items.len());
        self.run.done = count(done);
        self.run.first = count(first);
        let named = items.iter().skip(first).take(STEPS);
        self.step_names = named.map(|item| line(&item.text, MAX_STEP)).collect();
    }
}

/// `text` on one line, at most `most` characters long.
fn line(text: &str, most: usize) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let text = words.join(" ");
    if text.chars().count() <= most {
        return text;
    }
    let cut: String = text.chars().take(most - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The words of a chat, readable or sealed for one phone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Texts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Steps of the plan from [`Run::first`] on, one per line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<String>,
}

impl Texts {
    pub fn of(title: Option<&str>, steps: &[String]) -> Self {
        let title = title.map(|title| line(title, MAX_TITLE));
        Self {
            title: title.filter(|title| !title.is_empty()),
            steps: (!steps.is_empty()).then(|| steps.join("\n")),
        }
    }

    /// The words sealed for the phone that has `key`.
    #[cfg(feature = "asset-cipher")]
    pub fn seal(&self, key: &seal::Key, chat: &str) -> Self {
        let seal = |text: &Option<String>| key.seal(chat, text.as_deref()?);
        Self {
            title: seal(&self.title),
            steps: seal(&self.steps),
        }
    }
}

/// What a computer reports: all its chats with something to show. The report
/// replaces the computer's previous one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub computer: String,
    pub chats: Vec<ReportedChat>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportedChat {
    pub id: String,
    pub state: ProgressState,
    /// Epoch milliseconds.
    pub since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    /// Its words, sealed for each phone that follows the computer.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub texts: BTreeMap<String, Texts>,
}

/// The answer to a [`Report`]: the account's phones. A computer forgets the
/// phones that are not among them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reported {
    pub phones: Vec<String>,
}

/// Where a cloud computer reports [`CloudRuns`]. The server answers whether a
/// phone follows (`followed`).
pub const CLOUD_RUNS_PATH: [&str; 2] = ["runtime", "run-progress"];
/// Most runs in one [`CloudRuns`].
pub const MAX_RUNS: usize = 50;

/// How far runs on a cloud computer have come, by chat. The server knows
/// their states and titles already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRuns {
    pub storage_incarnation_id: String,
    pub runs: BTreeMap<String, NamedRun>,
}

/// One chat on a phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressChat {
    pub id: String,
    pub state: ProgressState,
    pub since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    /// Whether the words are sealed for this phone, as those of a chat on the
    /// person's own computer are.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sealed: bool,
    #[serde(flatten)]
    pub texts: Texts,
}

/// The order chats take on a phone: those that need the person first.
pub fn order(state: ProgressState, since: i64, id: &str) -> impl Ord + '_ {
    (state, std::cmp::Reverse(since), id)
}

/// What a phone shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Picture {
    /// The first [`ROWS`] chats in [`order`]. Only the first names its steps.
    pub chats: Vec<ProgressChat>,
    pub working: usize,
    pub waiting: usize,
}

impl Picture {
    pub fn of(mut chats: Vec<ProgressChat>) -> Self {
        let count = |state| chats.iter().filter(|chat| chat.state == state).count();
        let (working, waiting) = (count(ProgressState::Working), count(ProgressState::Waiting));
        chats.sort_by(|a, b| order(a.state, a.since, &a.id).cmp(&order(b.state, b.since, &b.id)));
        chats.truncate(ROWS);
        for chat in chats.iter_mut().skip(1) {
            chat.texts.steps = None;
        }
        Self {
            chats,
            working,
            waiting,
        }
    }

    pub fn live(&self) -> bool {
        self.working + self.waiting > 0
    }
}

/// A [`Picture`] on its way to a phone, in a push or as an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub picture: Picture,
    /// When it was true. A phone keeps the latest.
    pub at: i64,
    /// The chat to get the person's attention for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buzz: Option<String>,
}

/// A phone that wants the picture, as it registers with the account's server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phone {
    pub platform: Platform,
    pub push_token: String,
    /// iPhone: starts a Live Activity.
    #[serde(default)]
    pub start_token: Option<String>,
    /// iPhone: updates the Live Activity now shown.
    #[serde(default)]
    pub activity_token: Option<String>,
    /// iPhone: a development build, which Apple serves from another host.
    #[serde(default)]
    pub sandbox: bool,
    /// Its pictures carry no words, only states and numbers.
    #[serde(default)]
    pub hide_names: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }
}

/// Params of `FollowPhoneProgress`: a phone asks the computer it is connected
/// to for its progress. Without a key it stops asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowPhone {
    pub phone: String,
    /// 32 random bytes, base64.
    #[serde(default)]
    pub key: Option<String>,
}

/// An id made by a phone or a computer.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

/// Words sealed for one phone: AES-256-GCM as nonce, ciphertext and tag in
/// base64, bound to the chat's id.
#[cfg(feature = "asset-cipher")]
pub mod seal {
    use aes_gcm::{
        Aes256Gcm, KeyInit, Nonce,
        aead::{Aead, AeadCore, OsRng, Payload},
    };
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    pub struct Key(Aes256Gcm);

    impl Key {
        pub fn parse(encoded: &str) -> Option<Self> {
            let bytes = STANDARD.decode(encoded).ok()?;
            Aes256Gcm::new_from_slice(&bytes).ok().map(Self)
        }

        pub fn seal(&self, chat: &str, text: &str) -> Option<String> {
            let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
            let sealed = self
                .0
                .encrypt(
                    &nonce,
                    Payload {
                        msg: text.as_bytes(),
                        aad: chat.as_bytes(),
                    },
                )
                .ok()?;
            Some(STANDARD.encode([nonce.as_slice(), &sealed].concat()))
        }

        pub fn open(&self, chat: &str, sealed: &str) -> Option<String> {
            let bytes = STANDARD.decode(sealed).ok()?;
            let (nonce, sealed) = bytes.split_at_checked(12)?;
            let text = self
                .0
                .decrypt(
                    Nonce::from_slice(nonce),
                    Payload {
                        msg: sealed,
                        aad: chat.as_bytes(),
                    },
                )
                .ok()?;
            String::from_utf8(text).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionStatus;
    use chrono::Duration;
    use serde_json::json;

    fn session(status: &str, now: DateTime<Utc>) -> Session {
        serde_json::from_value(json!({
            "chatId": "chat", "deviceId": "computer", "status": status,
            "startedAt": now - Duration::minutes(3), "updatedAt": now,
        }))
        .unwrap()
    }

    fn chat(id: &str, state: ProgressState, since: i64) -> ProgressChat {
        ProgressChat {
            id: id.into(),
            state,
            since,
            run: None,
            sealed: false,
            texts: Texts::default(),
        }
    }

    #[test]
    fn a_running_chat_shows_until_its_computer_goes_quiet() {
        let now = Utc::now();
        let mut running = session("working", now);
        assert_eq!(
            ProgressState::of(&running, now),
            Some((ProgressState::Working, now - Duration::minutes(3)))
        );
        running.status = SessionStatus::AwaitingInput;
        running.last_urgent_at = Some(now - Duration::seconds(5));
        assert_eq!(
            ProgressState::of(&running, now),
            Some((ProgressState::Waiting, now - Duration::seconds(5)))
        );
        running.updated_at = now - Duration::minutes(2);
        assert_eq!(ProgressState::of(&running, now), None);
    }

    #[test]
    fn a_result_shows_for_a_while_unless_nobody_waited_for_it() {
        let now = Utc::now();
        let mut done = session("idle", now);
        assert_eq!(ProgressState::of(&done, now), None, "stopped by the person");
        done.last_completed_turn_at = Some(now - Duration::minutes(1));
        assert_eq!(
            ProgressState::of(&done, now).map(|(state, _)| state),
            Some(ProgressState::Done)
        );
        done.last_completed_turn_automatic = true;
        assert_eq!(ProgressState::of(&done, now), None);

        let mut failed = session("errored", now);
        failed.last_urgent_at = Some(now - Duration::minutes(1));
        assert_eq!(
            ProgressState::of(&failed, now).map(|(state, _)| state),
            Some(ProgressState::Failed)
        );
        let later = now + Duration::milliseconds(RESULT_MS);
        assert_eq!(ProgressState::of(&failed, later), None);
    }

    #[test]
    fn a_picture_names_what_needs_the_person_first_and_counts_the_rest() {
        use ProgressState::*;
        let picture = Picture::of(vec![
            chat("done", Done, 9),
            chat("old", Working, 1),
            chat("new", Working, 5),
            chat("question", Waiting, 2),
            chat("failed", Failed, 3),
        ]);
        let names: Vec<&str> = picture.chats.iter().map(|chat| chat.id.as_str()).collect();
        assert_eq!(names, ["question", "failed", "new"]);
        assert_eq!((picture.working, picture.waiting), (2, 1));
        assert!(picture.live());
        assert!(!Picture::of(vec![chat("done", Done, 9)]).live());
    }

    fn step(text: &str, status: TodoStatus) -> TodoItem {
        TodoItem::new(text, status)
    }

    #[test]
    fn a_plan_fills_up_from_the_start_and_names_the_steps_around_now() {
        use TodoStatus::*;
        let mut run = NamedRun::default();
        run.plan(&[
            step("Open a pull request", Pending),
            step("Run the\n  tests", InProgress),
            step("Find the slow query", Completed),
        ]);
        assert_eq!((run.run.done, run.run.steps, run.run.first), (1, 3, 0));
        let names = [
            "Find the slow query",
            "Run the tests",
            "Open a pull request",
        ];
        assert_eq!(run.step_names, names);
        // The names travel next to the number of steps.
        let sent = serde_json::to_string(&run).unwrap();
        assert_eq!(serde_json::from_str::<NamedRun>(&sent).unwrap(), run);

        let long: Vec<TodoItem> = (0..9)
            .map(|n| step(&n.to_string(), if n < 4 { Completed } else { Pending }))
            .collect();
        run.plan(&long);
        assert_eq!(
            (run.run.first, run.step_names.join("")),
            (2, "23456".into())
        );
        run.plan(&long[..4]);
        assert_eq!((run.run.first, run.step_names.len()), (0, 4));
        run.plan(&[]);
        assert_eq!(run, NamedRun::default());
    }

    #[test]
    fn words_are_cut_to_what_a_phone_shows() {
        let mut run = NamedRun::default();
        run.plan(&[step(&"long ".repeat(30), TodoStatus::Pending)]);
        let texts = Texts::of(Some(&"字".repeat(200)), &run.step_names);
        assert_eq!(texts.title.unwrap().chars().count(), MAX_TITLE);
        let step = texts.steps.unwrap();
        assert!(step.ends_with("long…") && step.chars().count() <= MAX_STEP);
        assert_eq!(Texts::of(Some(" "), &[]), Texts::default());
    }

    #[test]
    fn only_the_first_chat_names_its_steps() {
        let named = |id: &str, since| ProgressChat {
            texts: Texts::of(Some(id), &["Run the tests".into()]),
            ..chat(id, ProgressState::Working, since)
        };
        let picture = Picture::of(vec![named("old", 1), named("new", 5)]);
        let steps = picture.chats.iter().map(|chat| chat.texts.steps.as_deref());
        assert_eq!(steps.collect::<Vec<_>>(), [Some("Run the tests"), None]);
        assert_eq!(picture.chats[1].texts.title.as_deref(), Some("old"));
    }

    #[test]
    fn what_a_newer_computer_does_still_reads_as_work() {
        let run: Run = serde_json::from_value(json!({"doing": "painting", "new": 1})).unwrap();
        assert_eq!(run.doing, Doing::Working);
    }

    #[cfg(feature = "asset-cipher")]
    #[test]
    fn a_title_opens_only_with_the_phones_key_and_for_its_chat() {
        use base64::Engine as _;
        let key = |byte: u8| {
            let encoded = base64::engine::general_purpose::STANDARD.encode([byte; 32]);
            seal::Key::parse(&encoded).unwrap()
        };
        let sealed = key(1).seal("chat", "Fix the login page").unwrap();
        assert!(!sealed.contains("login"));
        assert_eq!(
            key(1).open("chat", &sealed).as_deref(),
            Some("Fix the login page")
        );
        assert_eq!(key(1).open("other", &sealed), None);
        assert_eq!(key(2).open("chat", &sealed), None);
        assert!(seal::Key::parse("short").is_none());
    }

    /// The same bytes as in the phones' tests.
    #[cfg(feature = "asset-cipher")]
    #[test]
    fn phones_open_the_format_computers_seal() {
        let key = seal::Key::parse("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").unwrap();
        let sealed = "AAECAwQFBgcICQoLAWuuO7GNpzvhLvDi38kIDOSzCIWJ6ghaoawKdEUmCdv0Fg==";
        assert_eq!(key.open("chat", sealed).unwrap(), "Fix the login page");
    }
}
