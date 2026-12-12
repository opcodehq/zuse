//! Bedtime lock: Zuse locks itself at a chosen time each night and opens again
//! in the morning. Unlocking early, or changing or turning off the schedule,
//! needs a passcode that someone else (a parent, a friend) sets.
//!
//! The schedule lives in its own `bedtime.json` beside `ui-settings.json`, so
//! resetting or corrupting the UI preferences never turns the lock off. The
//! lock is enforced by every window's shell: while it is active the window
//! shows only [`lock_screen`]. Agents that are already running keep running;
//! nothing is interrupted or lost.

pub mod lock_screen;

use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use gpui::{App, Global};
use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "bedtime.json";
const MINUTES_PER_DAY: u16 = 24 * 60;
/// PBKDF2-HMAC-SHA256 rounds for the passcode digest. Short numeric codes are
/// still guessable offline; this only makes each guess cost something.
const PASSCODE_ROUNDS: u32 = 120_000;
pub const PASSCODE_MIN_LEN: usize = 4;
/// Wrong guesses allowed before unlocking pauses.
const FREE_ATTEMPTS: u32 = 5;
/// The first pause; each further wrong guess doubles it, up to the cap.
const THROTTLE_BASE_SECS: i64 = 30;
const THROTTLE_MAX_SECS: i64 = 30 * 60;
/// How long before bedtime the heads-up toast appears.
pub const HEADS_UP_MINUTES: i64 = 10;

/// Monday-first weekday labels, matching [`BedtimeConfig::nights`].
pub const NIGHT_LABELS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Passcode {
    /// Hex salt, unique per passcode.
    salt: String,
    /// Hex PBKDF2-HMAC-SHA256 digest.
    digest: String,
    rounds: u32,
}

impl Passcode {
    pub fn new(code: &str) -> Self {
        let salt = hex(uuid::Uuid::new_v4().as_bytes());
        let digest = derive(code, &salt, PASSCODE_ROUNDS);
        Self {
            salt,
            digest,
            rounds: PASSCODE_ROUNDS,
        }
    }

    pub fn matches(&self, code: &str) -> bool {
        use subtle::ConstantTimeEq;
        let candidate = derive(code, &self.salt, self.rounds.max(1));
        candidate.as_bytes().ct_eq(self.digest.as_bytes()).into()
    }
}

fn derive(code: &str, salt: &str, rounds: u32) -> String {
    let mut out = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<sha2::Sha256>(code.as_bytes(), salt.as_bytes(), rounds, &mut out);
    hex(&out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A wall-clock time of day, in minutes after midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TimeOfDay(u16);

impl TimeOfDay {
    pub const fn new(hour: u16, minute: u16) -> Self {
        Self((hour * 60 + minute) % MINUTES_PER_DAY)
    }

    pub fn minutes(self) -> u16 {
        self.0 % MINUTES_PER_DAY
    }

    /// This time moved by `delta` minutes, wrapping around midnight.
    pub fn shifted(self, delta: i32) -> Self {
        let day = i32::from(MINUTES_PER_DAY);
        Self((i32::from(self.minutes()) + delta).rem_euclid(day) as u16)
    }

    fn on(self, date: NaiveDate) -> NaiveDateTime {
        let minutes = self.minutes();
        date.and_hms_opt(u32::from(minutes / 60), u32::from(minutes % 60), 0)
            .unwrap_or_else(|| date.and_hms_opt(0, 0, 0).unwrap_or_default())
    }

    /// `11:30 PM`.
    pub fn label(self) -> String {
        let minutes = self.minutes();
        let (hour, minute) = (minutes / 60, minutes % 60);
        let suffix = if hour < 12 { "AM" } else { "PM" };
        let hour12 = match hour % 12 {
            0 => 12,
            other => other,
        };
        format!("{hour12}:{minute:02} {suffix}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BedtimeConfig {
    pub enabled: bool,
    /// When the lock starts.
    pub lock_at: TimeOfDay,
    /// When Zuse opens again. Earlier than `lock_at` means the next morning.
    pub unlock_at: TimeOfDay,
    /// Monday-first: the nights a lock belongs to. A Friday-night lock is the
    /// Friday entry, whether it starts at 11 PM Friday or 1 AM Saturday.
    pub nights: [bool; 7],
    pub passcode: Option<Passcode>,
    /// A passcode unlock lasts until this instant, then the lock returns if
    /// it is still bedtime.
    pub unlocked_until: Option<DateTime<Utc>>,
    /// Wrong guesses since the last correct one. Persisted so restarting the
    /// app does not reset the pause.
    pub failed_attempts: u32,
    pub retry_after: Option<DateTime<Utc>>,
}

impl Default for BedtimeConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            lock_at: TimeOfDay::new(23, 30),
            unlock_at: TimeOfDay::new(7, 0),
            nights: [true; 7],
            passcode: None,
            unlocked_until: None,
            failed_attempts: 0,
            retry_after: None,
        }
    }
}

/// One night's locked span, in local wall-clock time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockWindow {
    pub start: NaiveDateTime,
    pub end: NaiveDateTime,
}

impl LockWindow {
    /// The lock for the night of `night`. A lock time before noon is after
    /// midnight, so it starts on the next calendar day.
    fn for_night(night: NaiveDate, lock_at: TimeOfDay, unlock_at: TimeOfDay) -> Self {
        let date = if lock_at.minutes() < 12 * 60 {
            night.succ_opt().unwrap_or(night)
        } else {
            night
        };
        let start = lock_at.on(date);
        let end_date = if unlock_at.minutes() > lock_at.minutes() {
            date
        } else {
            date.succ_opt().unwrap_or(date)
        };
        Self {
            start,
            end: unlock_at.on(end_date),
        }
    }

    fn contains(&self, now: NaiveDateTime) -> bool {
        self.start <= now && now < self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockFor {
    Minutes15,
    Hour,
    /// The rest of tonight's lock.
    Tonight,
}

impl UnlockFor {
    pub const ALL: [Self; 3] = [Self::Minutes15, Self::Hour, Self::Tonight];

    pub fn label(self) -> &'static str {
        match self {
            Self::Minutes15 => "15 minutes",
            Self::Hour => "1 hour",
            Self::Tonight => "Until morning",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasscodeError {
    /// Wrong passcode; `remaining` more guesses before a pause.
    Wrong { remaining: u32 },
    /// Too many wrong guesses; try again at this instant.
    Paused { until: DateTime<Utc> },
    /// No passcode is configured.
    Missing,
}

impl PasscodeError {
    pub fn message(self, now: DateTime<Utc>) -> String {
        match self {
            Self::Wrong { remaining: 0 } => "That passcode isn't right.".to_owned(),
            Self::Wrong { remaining: 1 } => {
                "That passcode isn't right. 1 try left before a pause.".to_owned()
            }
            Self::Wrong { remaining } => {
                format!("That passcode isn't right. {remaining} tries left before a pause.")
            }
            Self::Paused { until } => format!(
                "Too many wrong tries. Try again in {}.",
                countdown((until - now).max(Duration::seconds(1)))
            ),
            Self::Missing => "No bedtime passcode is set.".to_owned(),
        }
    }
}

impl BedtimeConfig {
    /// A schedule that can actually lock: on, with a passcode and a non-empty span.
    pub fn armed(&self) -> bool {
        self.enabled
            && self.passcode.is_some()
            && self.lock_at != self.unlock_at
            && self.nights.iter().any(|night| *night)
    }

    /// The scheduled lock covering `now`, ignoring any passcode unlock.
    pub fn window_at(&self, now: NaiveDateTime) -> Option<LockWindow> {
        if !self.armed() {
            return None;
        }
        (0..=2)
            .filter_map(|back| now.date().checked_sub_days(chrono::Days::new(back)))
            .filter(|night| self.nights[night.weekday().num_days_from_monday() as usize])
            .map(|night| LockWindow::for_night(night, self.lock_at, self.unlock_at))
            .find(|window| window.contains(now))
    }

    /// The next scheduled lock starting after `now`.
    pub fn next_window_after(&self, now: NaiveDateTime) -> Option<LockWindow> {
        if !self.armed() {
            return None;
        }
        (0..=8)
            .filter_map(|offset| {
                now.date()
                    .pred_opt()?
                    .checked_add_days(chrono::Days::new(offset))
            })
            .filter(|night| self.nights[night.weekday().num_days_from_monday() as usize])
            .map(|night| LockWindow::for_night(night, self.lock_at, self.unlock_at))
            .find(|window| window.start > now)
    }

    /// Whether the app is locked at this local time / instant.
    pub fn locked_at(&self, local: NaiveDateTime, utc: DateTime<Utc>) -> Option<LockWindow> {
        let window = self.window_at(local)?;
        match self.unlocked_until {
            Some(until) if until > utc => None,
            _ => Some(window),
        }
    }

    /// Check a passcode, applying and recording the wrong-guess pause.
    pub fn check_passcode(&mut self, code: &str, now: DateTime<Utc>) -> Result<(), PasscodeError> {
        let Some(passcode) = &self.passcode else {
            return Err(PasscodeError::Missing);
        };
        if let Some(until) = self.retry_after
            && until > now
        {
            return Err(PasscodeError::Paused { until });
        }
        if passcode.matches(code) {
            self.failed_attempts = 0;
            self.retry_after = None;
            return Ok(());
        }
        self.failed_attempts = self.failed_attempts.saturating_add(1);
        if self.failed_attempts < FREE_ATTEMPTS {
            return Err(PasscodeError::Wrong {
                remaining: FREE_ATTEMPTS - self.failed_attempts,
            });
        }
        let doublings = (self.failed_attempts - FREE_ATTEMPTS).min(16);
        let secs = (THROTTLE_BASE_SECS << doublings).min(THROTTLE_MAX_SECS);
        let until = now + Duration::seconds(secs);
        self.retry_after = Some(until);
        Err(PasscodeError::Paused { until })
    }

    /// Unlock early with the passcode. Returns when the unlock ends.
    pub fn unlock(
        &mut self,
        code: &str,
        span: UnlockFor,
        local: NaiveDateTime,
        now: DateTime<Utc>,
    ) -> Result<DateTime<Utc>, PasscodeError> {
        self.check_passcode(code, now)?;
        let window_end = self
            .window_at(local)
            .map(|window| local_to_utc(window.end))
            .unwrap_or(now);
        let until = match span {
            UnlockFor::Minutes15 => (now + Duration::minutes(15)).min(window_end),
            UnlockFor::Hour => (now + Duration::hours(1)).min(window_end),
            UnlockFor::Tonight => window_end,
        }
        .max(now);
        self.unlocked_until = Some(until);
        Ok(until)
    }

    /// Clear runtime fields that only matter while a schedule is in force.
    pub fn without_runtime_state(mut self) -> Self {
        self.unlocked_until = None;
        self
    }

    fn sanitized(mut self) -> Self {
        self.lock_at = TimeOfDay(self.lock_at.minutes());
        self.unlock_at = TimeOfDay(self.unlock_at.minutes());
        self
    }

    pub fn load(data_dir: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(Self::path(data_dir)) else {
            return Self::default();
        };
        match serde_json::from_str::<Self>(&text) {
            Ok(config) => config.sanitized(),
            Err(err) => {
                tracing::warn!(error = %err, "bedtime.json unreadable; bedtime lock is off");
                Self::default()
            }
        }
    }

    /// Write atomically (temp file + rename), privately readable on Unix.
    pub fn save(&self, data_dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let path = Self::path(data_dir);
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        std::fs::write(&tmp, json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &path)
    }

    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(FILE_NAME)
    }
}

/// Local wall-clock time to an instant; skipped DST times resolve forward.
pub fn local_to_utc(local: NaiveDateTime) -> DateTime<Utc> {
    Local
        .from_local_datetime(&local)
        .earliest()
        .or_else(|| {
            Local
                .from_local_datetime(&(local + Duration::hours(1)))
                .earliest()
        })
        .map(|time| time.with_timezone(&Utc))
        .unwrap_or_else(|| Utc.from_utc_datetime(&local))
}

/// `7h 12m`, `12m`, `45s`.
pub fn countdown(span: Duration) -> String {
    let secs = span.num_seconds().max(0);
    let (hours, minutes) = (secs / 3600, (secs % 3600) / 60);
    match (hours, minutes) {
        (0, 0) => format!("{secs}s"),
        (0, minutes) => format!("{minutes}m"),
        (hours, 0) => format!("{hours}h"),
        (hours, minutes) => format!("{hours}h {minutes}m"),
    }
}

/// `tonight`, `tomorrow`, or a weekday name, for "locks … at 11:30 PM".
pub fn day_phrase(start: NaiveDateTime, now: NaiveDateTime) -> String {
    let days = (start.date() - now.date()).num_days();
    match days {
        0 if start.time() >= chrono::NaiveTime::from_hms_opt(17, 0, 0).unwrap_or_default() => {
            "tonight".to_owned()
        }
        0 => "today".to_owned(),
        1 => "tomorrow".to_owned(),
        _ => format!("on {}", start.format("%A")),
    }
}

// ---- app-wide store ----

/// The single owner and writer of `bedtime.json`.
pub struct BedtimeStore {
    config: BedtimeConfig,
    data_dir: PathBuf,
    /// The lock screen shown from Settings without a schedule in force.
    /// Since when the preview has shown, if it is showing.
    preview: Option<NaiveDateTime>,
    /// The night whose heads-up toast already showed.
    warned_for: Option<NaiveDateTime>,
}

impl Global for BedtimeStore {}

pub fn init(data_dir: impl Into<PathBuf>, cx: &mut App) {
    let data_dir = data_dir.into();
    let mut config = BedtimeConfig::load(&data_dir);
    // The developer override for screenshots and manual checks: start a
    // throwaway preview without touching the saved schedule.
    let preview = std::env::var("ZUSE_BEDTIME_PREVIEW")
        .is_ok_and(|value| value == "1")
        .then(|| Local::now().naive_local());
    if let Some(until) = config.unlocked_until
        && until <= Utc::now()
    {
        config.unlocked_until = None;
    }
    cx.set_global(BedtimeStore {
        config,
        data_dir,
        preview,
        warned_for: None,
    });
}

pub fn config(cx: &App) -> BedtimeConfig {
    cx.try_global::<BedtimeStore>()
        .map(|store| store.config.clone())
        .unwrap_or_default()
}

fn now() -> (NaiveDateTime, DateTime<Utc>) {
    (Local::now().naive_local(), Utc::now())
}

/// What the lock screen shows, or `None` while the app is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Locked {
    /// When tonight's lock began (for a preview, when it opened).
    pub starts_at: NaiveDateTime,
    pub opens_at: NaiveDateTime,
    pub preview: bool,
}

pub fn locked(cx: &App) -> Option<Locked> {
    let store = cx.try_global::<BedtimeStore>()?;
    let (local, utc) = now();
    if let Some(window) = store.config.locked_at(local, utc) {
        return Some(Locked {
            starts_at: window.start,
            opens_at: window.end,
            preview: false,
        });
    }
    let since = store.preview?;
    // A preview looks like a lock that began a moment ago and lasts until
    // the schedule's next opening time.
    let opens_at = store
        .config
        .next_window_after(local)
        .map(|window| window.end)
        .unwrap_or_else(|| {
            LockWindow::for_night(local.date(), store.config.lock_at, store.config.unlock_at).end
        });
    Some(Locked {
        starts_at: since.min(opens_at),
        opens_at,
        preview: true,
    })
}

/// When the lock next starts or ends, for the shell's redraw timer.
pub fn next_change(cx: &App) -> Option<DateTime<Utc>> {
    let store = cx.try_global::<BedtimeStore>()?;
    let (local, utc) = now();
    let config = &store.config;
    let mut candidates = Vec::new();
    if let Some(window) = config.window_at(local) {
        candidates.push(local_to_utc(window.end));
    }
    if let Some(until) = config.unlocked_until.filter(|until| *until > utc) {
        candidates.push(until);
    }
    if let Some(retry) = config.retry_after.filter(|retry| *retry > utc) {
        candidates.push(retry);
    }
    if let Some(next) = config.next_window_after(local) {
        let start = local_to_utc(next.start);
        candidates.push(start);
        candidates.push(start - Duration::minutes(HEADS_UP_MINUTES));
    }
    candidates.into_iter().filter(|time| *time > utc).min()
}

/// The heads-up toast's message, returned once per night when bedtime is
/// within [`HEADS_UP_MINUTES`].
pub fn take_heads_up(cx: &mut App) -> Option<String> {
    let store = cx.try_global::<BedtimeStore>()?;
    let (local, _) = now();
    let next = store.config.next_window_after(local)?;
    let left = next.start - local;
    if left > Duration::minutes(HEADS_UP_MINUTES) || store.warned_for == Some(next.start) {
        return None;
    }
    let message = format!(
        "Bedtime in {}. Zuse locks at {}, so wrap up and save your work.",
        countdown(left + Duration::seconds(59)),
        store.config.lock_at.label()
    );
    cx.global_mut::<BedtimeStore>().warned_for = Some(next.start);
    Some(message)
}

fn persist(cx: &mut App, mutate: impl FnOnce(&mut BedtimeConfig)) -> io::Result<()> {
    let Some(store) = cx.try_global::<BedtimeStore>() else {
        return Ok(());
    };
    let mut next = store.config.clone();
    mutate(&mut next);
    next.save(&store.data_dir)?;
    cx.global_mut::<BedtimeStore>().config = next;
    cx.refresh_windows();
    Ok(())
}

/// Save a new or changed schedule. First-time setup passes the new passcode;
/// changes made after [`verify`] may pass `None` to keep the current one.
pub fn save_schedule(
    lock_at: TimeOfDay,
    unlock_at: TimeOfDay,
    nights: [bool; 7],
    passcode: Option<&str>,
    cx: &mut App,
) -> io::Result<()> {
    persist(cx, |config| {
        config.enabled = true;
        config.lock_at = lock_at;
        config.unlock_at = unlock_at;
        config.nights = nights;
        if let Some(code) = passcode {
            config.passcode = Some(Passcode::new(code));
        }
        config.unlocked_until = None;
        config.failed_attempts = 0;
        config.retry_after = None;
    })
}

/// Turn the lock off and forget the passcode.
pub fn turn_off(cx: &mut App) -> io::Result<()> {
    persist(cx, |config| {
        *config = BedtimeConfig {
            lock_at: config.lock_at,
            unlock_at: config.unlock_at,
            nights: config.nights,
            ..BedtimeConfig::default()
        };
    })
}

/// Check the passcode before a protected change, counting wrong guesses.
pub fn verify(code: &str, cx: &mut App) -> Result<(), PasscodeError> {
    let (_, utc) = now();
    let mut result = Err(PasscodeError::Missing);
    let saved = persist(cx, |config| result = config.check_passcode(code, utc));
    if let Err(err) = saved {
        tracing::warn!(error = %err, "could not record bedtime passcode attempt");
    }
    result
}

/// Unlock early from the lock screen.
pub fn unlock(code: &str, span: UnlockFor, cx: &mut App) -> Result<DateTime<Utc>, PasscodeError> {
    let (local, utc) = now();
    let mut result = Err(PasscodeError::Missing);
    let saved = persist(cx, |config| result = config.unlock(code, span, local, utc));
    if let Err(err) = saved {
        tracing::warn!(error = %err, "could not save bedtime unlock");
    }
    result
}

pub fn set_preview(preview: bool, cx: &mut App) {
    if cx.has_global::<BedtimeStore>() {
        cx.global_mut::<BedtimeStore>().preview = preview.then(|| Local::now().naive_local());
    }
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(date: (i32, u32, u32), hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(date.0, date.1, date.2)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
    }

    fn armed(lock_at: TimeOfDay, unlock_at: TimeOfDay) -> BedtimeConfig {
        BedtimeConfig {
            enabled: true,
            lock_at,
            unlock_at,
            passcode: Some(Passcode::new("2468")),
            ..BedtimeConfig::default()
        }
    }

    // 2026-12-09 is a Wednesday.
    const WED: (i32, u32, u32) = (2026, 12, 9);
    const THU: (i32, u32, u32) = (2026, 12, 10);

    #[test]
    fn overnight_lock_covers_late_evening_and_early_morning_only() {
        let config = armed(TimeOfDay::new(23, 30), TimeOfDay::new(7, 0));
        assert!(config.window_at(at(WED, 23, 29)).is_none());
        let window = config.window_at(at(WED, 23, 30)).unwrap();
        assert_eq!(window.end, at(THU, 7, 0));
        // Past midnight still belongs to Wednesday night's lock.
        assert_eq!(
            config.window_at(at(THU, 3, 15)).unwrap().start,
            at(WED, 23, 30)
        );
        // Opens again in the morning.
        assert!(config.window_at(at(THU, 7, 0)).is_none());
        assert!(config.window_at(at(THU, 12, 0)).is_none());
    }

    #[test]
    fn after_midnight_lock_belongs_to_the_night_before() {
        let mut config = armed(TimeOfDay::new(1, 0), TimeOfDay::new(6, 30));
        assert!(config.window_at(at(THU, 0, 59)).is_none());
        let window = config.window_at(at(THU, 1, 0)).unwrap();
        assert_eq!((window.start, window.end), (at(THU, 1, 0), at(THU, 6, 30)));
        assert!(config.window_at(at(WED, 23, 0)).is_none());
        // Wednesday night off: 1 AM Thursday stays open.
        config.nights[2] = false;
        assert!(config.window_at(at(THU, 2, 0)).is_none());
    }

    #[test]
    fn nights_follow_the_evening_the_lock_starts() {
        let mut config = armed(TimeOfDay::new(23, 0), TimeOfDay::new(7, 0));
        // Wednesday night off: the Thursday small hours stay open too.
        config.nights[2] = false;
        assert!(config.window_at(at(WED, 23, 30)).is_none());
        assert!(config.window_at(at(THU, 2, 0)).is_none());
        assert!(config.window_at(at(THU, 23, 30)).is_some());
        assert_eq!(
            config.next_window_after(at(WED, 12, 0)).unwrap().start,
            at(THU, 23, 0)
        );
    }

    #[test]
    fn nothing_locks_without_a_passcode_or_while_off() {
        let mut config = armed(TimeOfDay::new(22, 0), TimeOfDay::new(7, 0));
        config.passcode = None;
        assert!(config.window_at(at(WED, 23, 0)).is_none());
        let mut config = armed(TimeOfDay::new(22, 0), TimeOfDay::new(7, 0));
        config.enabled = false;
        assert!(config.window_at(at(WED, 23, 0)).is_none());
        let same = armed(TimeOfDay::new(7, 0), TimeOfDay::new(7, 0));
        assert!(same.window_at(at(WED, 7, 0)).is_none());
    }

    #[test]
    fn wrong_passcode_never_unlocks_and_pauses_after_repeated_guesses() {
        let mut config = armed(TimeOfDay::new(23, 0), TimeOfDay::new(7, 0));
        let local = at(WED, 23, 45);
        let now = Utc::now();
        for remaining in (1..FREE_ATTEMPTS).rev() {
            assert_eq!(
                config.unlock("0000", UnlockFor::Tonight, local, now),
                Err(PasscodeError::Wrong { remaining })
            );
        }
        let paused = config.unlock("0000", UnlockFor::Tonight, local, now);
        assert!(matches!(paused, Err(PasscodeError::Paused { .. })));
        // The right code is refused too until the pause ends.
        assert!(matches!(
            config.unlock("2468", UnlockFor::Tonight, local, now),
            Err(PasscodeError::Paused { .. })
        ));
        assert!(config.unlocked_until.is_none());
        let later = now + Duration::seconds(THROTTLE_BASE_SECS + 1);
        assert!(config.unlock("2468", UnlockFor::Hour, local, later).is_ok());
        assert_eq!(config.failed_attempts, 0);
    }

    #[test]
    fn early_unlock_expires_and_never_outlasts_the_night() {
        let mut config = armed(TimeOfDay::new(23, 0), TimeOfDay::new(7, 0));
        let local = at(WED, 23, 45);
        let utc = local_to_utc(local);
        let until = config.unlock("2468", UnlockFor::Hour, local, utc).unwrap();
        assert_eq!(until, utc + Duration::hours(1));
        assert!(config.locked_at(local, utc).is_none());
        // The lock comes back once the hour is over.
        let after = local + Duration::minutes(61);
        assert!(config.locked_at(after, local_to_utc(after)).is_some());
        // An hour bought at 6:30 AM ends with the night at 7:00.
        let dawn = at(THU, 6, 30);
        let until = config
            .unlock("2468", UnlockFor::Hour, dawn, local_to_utc(dawn))
            .unwrap();
        assert_eq!(until, local_to_utc(at(THU, 7, 0)));
    }

    #[test]
    fn saved_schedule_survives_a_restart_and_bad_files_do_not_crash() {
        let dir = tempfile::tempdir().unwrap();
        let config = armed(TimeOfDay::new(23, 30), TimeOfDay::new(7, 0));
        config.save(dir.path()).unwrap();
        let loaded = BedtimeConfig::load(dir.path());
        assert!(loaded.passcode.as_ref().unwrap().matches("2468"));
        assert!(!loaded.passcode.as_ref().unwrap().matches("2469"));
        assert!(loaded.window_at(at(WED, 23, 45)).is_some());
        std::fs::write(BedtimeConfig::path(dir.path()), "{not json").unwrap();
        assert!(!BedtimeConfig::load(dir.path()).armed());
    }
}
