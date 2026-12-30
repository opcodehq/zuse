//! What each account uses of the relay today.
use super::now_ms;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::sync::Semaphore;

/// Computers one account can have on the relay at a time.
const HOSTS: usize = 8;
/// Sessions of one account at a time. A computer takes at most 64 itself.
const SESSIONS: usize = 128;
const DAY_MS: i64 = 86_400_000;

#[derive(Default)]
struct Used {
    day: i64,
    bytes: u64,
}
pub(super) struct Account {
    /// Bytes passed on per UTC day, or no limit.
    daily: Option<u64>,
    used: Mutex<Used>,
    pub(super) hosts: Arc<Semaphore>,
    pub(super) sessions: Arc<Semaphore>,
}
impl Account {
    pub(super) fn new(daily: Option<u64>) -> Self {
        Self {
            daily,
            used: Mutex::default(),
            hosts: Arc::new(Semaphore::new(HOSTS)),
            sessions: Arc::new(Semaphore::new(SESSIONS)),
        }
    }
    fn today(&self) -> MutexGuard<'_, Used> {
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        let day = now_ms().div_euclid(DAY_MS);
        if used.day != day {
            *used = Used { day, bytes: 0 };
        }
        used
    }
    /// Counts what is about to be passed on. False once the day is used up.
    pub(super) fn take(&self, bytes: usize) -> bool {
        let mut used = self.today();
        used.bytes = used.bytes.saturating_add(bytes as u64);
        self.daily.is_none_or(|daily| used.bytes <= daily)
    }
    /// When the account can go on, if today is used up.
    pub(super) fn paused_until(&self) -> Option<i64> {
        let used = self.today();
        self.daily
            .is_some_and(|daily| used.bytes >= daily)
            .then_some((used.day + 1) * DAY_MS)
    }
}

/// Kept in memory only: a restart of the relay starts the day over.
pub(super) struct Accounts {
    daily: Option<u64>,
    known: Mutex<HashMap<String, Arc<Account>>>,
}
impl Accounts {
    pub(super) fn new(daily: Option<u64>) -> Self {
        Self {
            daily,
            known: Mutex::default(),
        }
    }
    pub(super) fn get(&self, name: &str) -> Arc<Account> {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(account) = known.get(name) {
            return account.clone();
        }
        // One that isn't connected and used nothing today says nothing.
        known.retain(|_, account| Arc::strong_count(account) > 1 || account.today().bytes > 0);
        let account = Arc::new(Account::new(self.daily));
        known.insert(name.to_owned(), account.clone());
        account
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_stops_at_its_daily_limit_and_others_go_on() {
        let accounts = Accounts::new(Some(100));
        let one = accounts.get("one");
        assert!(one.take(100));
        assert!(one.paused_until().is_some_and(|until| until > now_ms()));
        assert!(!accounts.get("one").take(1));
        assert!(accounts.get("two").take(100));
        // The next day starts from nothing.
        one.used.lock().unwrap().day -= 1;
        assert_eq!(one.paused_until(), None);
        assert!(one.take(100));
    }

    #[test]
    fn use_is_remembered_after_every_connection_is_gone() {
        let accounts = Accounts::new(Some(100));
        assert!(!accounts.get("one").take(101));
        accounts.get("two");
        accounts.get("three");
        assert!(accounts.get("one").paused_until().is_some());
        assert!(accounts.known.lock().unwrap().len() < 3);
    }
}
