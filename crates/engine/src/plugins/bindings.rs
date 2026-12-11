use super::*;

pub(super) fn open_bindings(root: &Path) -> anyhow::Result<Connection> {
    let db = Connection::open(root.join("plugin-sessions.sqlite"))?;
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS bindings(chat_id TEXT PRIMARY KEY, subject TEXT NOT NULL);")?;
    let has_tenant = db
        .prepare("PRAGMA table_info(bindings)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?
        .iter()
        .any(|name| name == "tenant");
    if !has_tenant {
        db.execute_batch("ALTER TABLE bindings ADD COLUMN tenant TEXT;")?;
    }
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS preferences(subject TEXT PRIMARY KEY, tenant TEXT NOT NULL);",
    )?;
    Ok(db)
}
pub(super) fn selected(db: &Connection, subject: &str) -> Result<String, PluginError> {
    db.query_row(
        "SELECT tenant FROM preferences WHERE subject=?1",
        [subject],
        |row| row.get(0),
    )
    .optional()
    .map(|tenant| tenant.unwrap_or_else(|| format!("personal:{subject}")))
    .map_err(|_| PluginError::Unavailable)
}
#[cfg(test)]
pub(super) fn bind_workspace(
    db: &Connection,
    chat_id: &str,
    subject: &str,
    workspace: &str,
) -> anyhow::Result<String> {
    bind_workspace_with_legacy(db, chat_id, subject, workspace, false)
}
pub(super) fn bind_workspace_with_legacy(
    db: &Connection,
    chat_id: &str,
    subject: &str,
    workspace: &str,
    owned_historical_chat: bool,
) -> anyhow::Result<String> {
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO bindings(chat_id,subject,tenant) VALUES(?1,?2,?3)",
        params![chat_id, subject, workspace],
    )?;
    let (owner, tenant): (String, Option<String>) = tx.query_row(
        "SELECT subject,tenant FROM bindings WHERE chat_id=?1",
        [chat_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    anyhow::ensure!(owner == subject, "The plugin account changed.");
    let personal = format!("personal:{subject}");
    if owned_historical_chat && tenant.as_deref().is_none_or(|tenant| tenant == personal) {
        // Keep historical personal tools personal. Record which authenticated
        // workspace/user profile proved ownership; never rewrite its tenant.
        tx.execute_batch("CREATE TABLE IF NOT EXISTS legacy_workspace_bindings(chat_id TEXT NOT NULL,subject TEXT NOT NULL,workspace TEXT NOT NULL,tenant TEXT NOT NULL,PRIMARY KEY(chat_id,subject,workspace))")?;
        tx.execute(
            "INSERT OR IGNORE INTO legacy_workspace_bindings VALUES(?1,?2,?3,?4)",
            params![chat_id, subject, workspace, personal],
        )?;
        tx.commit()?;
        return Ok(personal);
    }
    anyhow::ensure!(
        tenant.as_deref() == Some(workspace),
        "This chat needs an explicit plugin workspace migration."
    );
    tx.commit()?;
    Ok(workspace.to_owned())
}
/// Binds a chat of a personal profile. New chats use Personal: the plugin
/// workspace selection no longer decides a chat's plugins (a workspace
/// profile binds its workspace instead, see `bind_workspace_with_legacy`).
/// Chats bound before keep their workspace, so earlier workspace chats keep
/// their tools, now joined by the account's personal plugins.
pub(super) fn bind(db: &Connection, chat_id: &str, subject: &str) -> anyhow::Result<String> {
    let selected = format!("personal:{subject}");
    // The transaction also fences independent database readers during migration.
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT OR IGNORE INTO bindings(chat_id,subject,tenant) VALUES (?1,?2,?3)",
        params![chat_id, subject, selected],
    )?;
    let (owner, tenant): (String, Option<String>) = tx.query_row(
        "SELECT subject,tenant FROM bindings WHERE chat_id=?1",
        [chat_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if owner != subject {
        return Err(PluginError::AccountChanged.into());
    }
    // Historical sessions used Personal. Never relabel one after a workspace switch.
    let tenant = tenant.unwrap_or_else(|| format!("personal:{owner}"));
    tx.execute(
        "UPDATE bindings SET tenant=?2 WHERE chat_id=?1 AND tenant IS NULL",
        params![chat_id, tenant],
    )?;
    tx.commit()?;
    Ok(tenant)
}
