//! Rows held in memory by their version (EGRESS-7, EGRESS-18, EGRESS-19).
//!
//! `xmin` and `ctid` name a row's version: every update of any column moves
//! them, whatever code made it, also inside its own transaction. A statement
//! is told the version held and sends the row's text only when it has another
//! one. It still runs each time, with the lock the caller asks for, so the
//! answer is always what the database has now.
use super::held::Held;
use std::sync::Arc;

/// The version of the row `$alias` stands for, in a statement.
macro_rules! version {
    ($alias:literal) => {
        concat!(
            $alias,
            ".tableoid::text||'.'||",
            $alias,
            ".xmin::text||",
            $alias,
            ".ctid::text"
        )
    };
}
pub(crate) use version;

/// The two columns [`Versions::received`] takes, given the version held as
/// `$held`: the version of the row `$alias` stands for, and `$text` of it when
/// that is another one.
macro_rules! columns {
    ($alias:literal, $held:literal, $text:literal) => {
        concat!(
            $crate::db::versions::version!($alias),
            " AS version,CASE WHEN ",
            $crate::db::versions::version!($alias),
            " IS DISTINCT FROM ",
            $held,
            "::text THEN ",
            $text,
            " END AS row"
        )
    };
}
pub(crate) use columns;

#[derive(Clone)]
pub(crate) struct Known {
    version: Arc<str>,
    text: Arc<str>,
}

impl Known {
    pub(crate) fn version(known: &Option<Self>) -> Option<&str> {
        known.as_ref().map(|known| &*known.version)
    }
}

/// The last text read of each row, by the key its reader gives it.
pub(crate) struct Versions(Held<Known>);

impl Versions {
    /// Hold at most `limit` bytes. The API runs in 384 MB.
    pub(crate) fn new(limit: usize) -> Self {
        Self(Held::new(limit))
    }

    /// What is held of `key`, to compare with in a statement that selects
    /// [`columns!`].
    pub(crate) fn known(&self, key: &str) -> Option<Known> {
        self.0.get(key)
    }

    /// The text a statement selecting [`columns!`] answered with: what it
    /// sent, or `known` when the database said that is still the version it
    /// has.
    pub(crate) fn received(
        &self,
        key: &str,
        known: Option<Known>,
        version: String,
        text: Option<String>,
    ) -> Result<Arc<str>, sqlx::Error> {
        match (text, known) {
            (Some(text), _) => {
                let text: Arc<str> = text.into();
                let bytes = key.len() + version.len() + text.len();
                let known = Known {
                    version: version.into(),
                    text: text.clone(),
                };
                self.0.put(key, known, bytes);
                Ok(text)
            }
            (None, Some(known)) if *known.version == *version => Ok(known.text),
            (None, _) => Err(sqlx::Error::RowNotFound),
        }
    }
}
