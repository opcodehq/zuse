//! Catalog cache generations shared across controllers in this process.
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};

#[derive(Clone, Copy)]
pub(super) struct CacheScope<'a> {
    pub origin: &'a str,
    pub account: &'a str,
    pub organization: Option<&'a str>,
    pub hosted: bool,
}

type ScopeKey = (String, String, Option<String>, bool);

#[derive(Default)]
struct Revisions {
    next: u64,
    all: u64,
    scopes: HashMap<ScopeKey, u64>,
}

static REVISIONS: LazyLock<Mutex<Revisions>> = LazyLock::new(Mutex::default);

impl CacheScope<'_> {
    fn key(self) -> ScopeKey {
        (
            self.origin.to_owned(),
            self.account.to_owned(),
            self.organization.map(str::to_owned),
            self.hosted,
        )
    }

    fn current(self, revisions: &Revisions) -> u64 {
        revisions
            .scopes
            .get(&self.key())
            .copied()
            .unwrap_or(revisions.all)
    }

    pub fn revision(self) -> u64 {
        self.current(&REVISIONS.lock().unwrap())
    }

    pub fn if_current<T>(self, revision: u64, use_cache: impl FnOnce() -> T) -> Option<T> {
        let current = REVISIONS.lock().unwrap();
        (revision == self.current(&current)).then(use_cache)
    }

    pub fn invalidate(self, clear: impl FnOnce()) {
        let mut revisions = REVISIONS.lock().unwrap();
        revisions.next += 1;
        let revision = revisions.next;
        revisions.scopes.insert(self.key(), revision);
        clear();
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn invalidate_all(clear: impl FnOnce()) {
    let mut revisions = REVISIONS.lock().unwrap();
    revisions.next += 1;
    revisions.all = revisions.next;
    revisions.scopes.clear();
    clear();
}
