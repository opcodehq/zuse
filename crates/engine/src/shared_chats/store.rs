//! The links made on this computer. The secret of a link exists here and in
//! the link, nowhere else, so the file is private like other credentials.
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Mutex};
use uuid::Uuid;
use zuse_protocol::shared_chats::Audience;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Link {
    pub id: Uuid,
    pub chat: String,
    pub account: String,
    pub secret: String,
    pub host_token: String,
    /// The web app that opens it. Empty until the server has answered.
    #[serde(default)]
    pub origin: String,
    pub created_at: i64,
    /// Zero until the server has answered.
    pub expires_at: i64,
    /// Who it is for, by email address. The server only gets a hash of each.
    pub audience: Audience,
    /// Stop was chosen; kept until the server confirms.
    #[serde(default)]
    pub stopping: bool,
    /// What the kept copy says, so an unchanged chat isn't uploaded again.
    #[serde(default)]
    pub kept: Option<String>,
}
impl Link {
    pub(super) fn url(&self) -> String {
        format!("{}/j/{}#{}", self.origin, self.id, self.secret)
    }
    /// The chat has this link, whether or not it has run out.
    pub(super) fn active(&self) -> bool {
        !self.stopping && !self.origin.is_empty()
    }
    pub(super) fn expired(&self) -> bool {
        self.expires_at <= chrono::Utc::now().timestamp_millis()
    }
}

pub(super) struct Store(Mutex<Connection>);
impl Store {
    pub(super) fn open(root: &Path) -> Result<Self> {
        let path = root.join("shared-chats.sqlite");
        let db = Connection::open(&path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS links (chat TEXT PRIMARY KEY, value TEXT NOT NULL)",
        )?;
        Ok(Self(Mutex::new(db)))
    }
    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub(super) fn get(&self, chat: &str) -> Result<Option<Link>> {
        read(&self.db(), chat)
    }
    pub(super) fn all(&self) -> Result<Vec<Link>> {
        let db = self.db();
        let mut rows = db.prepare("SELECT value FROM links ORDER BY chat")?;
        let rows = rows.query_map([], |row| row.get::<_, String>(0))?;
        let mut links = Vec::new();
        for value in rows {
            // One that can't be read mustn't keep the others, or the app, from working.
            match value
                .map_err(anyhow::Error::from)
                .and_then(|value| Ok(serde_json::from_str(&value)?))
            {
                Ok(link) => links.push(link),
                Err(error) => tracing::warn!(%error, "A shared chat link could not be read"),
            }
        }
        Ok(links)
    }
    pub(super) fn put(&self, link: &Link) -> Result<()> {
        write(&self.db(), link)
    }
    /// Changes the chat's link if it is still this one. Nothing else can
    /// change it in between: a stop must never be written over.
    pub(super) fn change(
        &self,
        id: Uuid,
        chat: &str,
        change: impl FnOnce(&mut Link),
    ) -> Result<()> {
        let db = self.db();
        if let Some(mut link) = read(&db, chat)?.filter(|link| link.id == id) {
            change(&mut link);
            write(&db, &link)?;
        }
        Ok(())
    }
    pub(super) fn remove(&self, id: Uuid, chat: &str) -> Result<()> {
        let db = self.db();
        if read(&db, chat)?.is_some_and(|link| link.id == id) {
            db.execute("DELETE FROM links WHERE chat=?1", [chat])?;
        }
        Ok(())
    }
}
fn read(db: &Connection, chat: &str) -> Result<Option<Link>> {
    let value: Option<String> = db
        .query_row("SELECT value FROM links WHERE chat=?1", [chat], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(value
        .map(|value| serde_json::from_str(&value))
        .transpose()?)
}
fn write(db: &Connection, link: &Link) -> Result<()> {
    db.execute(
        "INSERT INTO links VALUES (?1,?2) ON CONFLICT(chat) DO UPDATE SET value=excluded.value",
        params![link.chat, serde_json::to_string(link)?],
    )?;
    Ok(())
}
