//! Same-home collaboration. Both owners must opt in. A request can make one
//! round trip per peer. A reply can never be used to start another consultation.
use super::*;
use serde_json::{Value, json};

pub(super) fn enabled(a: &Intern, b: &Intern) -> bool {
    a.id != b.id
        && a.status == InternStatus::Active
        && b.status == InternStatus::Active
        && a.config.home_device_id == b.config.home_device_id
        && a.config.collaborators.contains(&b.id)
        && b.config.collaborators.contains(&a.id)
}

pub(super) fn consult(
    tx: &rusqlite::Transaction<'_>,
    sender: &Intern,
    peer: &str,
    source: &str,
    text: &str,
) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 8192,
        "Provide a message up to 8192 bytes"
    );
    let state: String = tx
        .query_row("SELECT state FROM interns WHERE id=?1", [peer], |r| {
            r.get(0)
        })
        .context("Peer unavailable")?;
    let target: Intern = serde_json::from_str(&state)?;
    ensure!(
        enabled(sender, &target),
        "Both Interns must enable collaboration"
    );
    let (kind, summary): (String, String) = tx
        .query_row(
            "SELECT kind,summary FROM intern_events WHERE id=? AND intern=? AND acknowledged=0",
            params![source, sender.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .context("Consultation requires an open request")?;
    let event_kind = match kind.as_str() {
        requests::OWNER_REQUEST => "consultation",
        "consultation" if serde_json::from_str::<Value>(&summary)?["from"] == peer => {
            "consultationReply"
        }
        _ => bail!("Only the requesting Intern can receive one reply"),
    };
    let id = supervision::event_id(&[event_kind, source, &sender.id, peer]);
    let body = json!({"from":sender.id,"name":sender.config.name,"message":text}).to_string();
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO intern_events VALUES(?1,?2,'',?3,?4,0)",
        params![id, peer, event_kind, body],
    )?;
    ensure!(inserted == 1, "This consultation was already delivered");
    if event_kind == "consultationReply" {
        tx.execute(
            "UPDATE intern_events SET acknowledged=1 WHERE intern=? AND id=?",
            params![sender.id, source],
        )?;
    }
    Ok(())
}

impl Interns {
    pub(crate) fn shared_files(&self, id: &str, peer: &str, path: Option<&str>) -> Result<Value> {
        {
            // Checked in order with commands; the files are read after, with
            // no lock held, since they may be on the Drive.
            let _guard = self.admission()?;
            ensure!(
                enabled(&self.get(id)?, &self.get(peer)?),
                "Peer access unavailable"
            );
        }
        if let Some(path) = path {
            files::check_stored(path)?;
            ensure!(
                path.starts_with("shared/") && path.ends_with(".md"),
                "Only shared Markdown is available"
            );
            let file = self.file(peer, path)?;
            ensure!(!file.deleted, "File unavailable");
            return Ok(serde_json::to_value(file)?);
        }
        let paths: Vec<String> = if let Some(remote) = self.remote_files() {
            remote
                .list(peer)?
                .files
                .into_iter()
                .map(|f| f.path)
                .collect()
        } else {
            let db = self
                .inner
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Storage unavailable"))?;
            files::live(&db, peer)?.into_keys().collect()
        };
        Ok(json!(
            paths
                .into_iter()
                .filter(|p| p.starts_with("shared/") && p.ends_with(".md"))
                .collect::<Vec<_>>()
        ))
    }

    /// Use the durable wake queue. One event per UTC week, even after restart.
    pub(super) fn queue_review(&self, intern: &Intern, now: i64) -> Result<()> {
        if !intern.config.weekly_review || intern.status != InternStatus::Active {
            return Ok(());
        }
        let week = (now + 3 * 86400).div_euclid(7 * 86400);
        let id = supervision::event_id(&["memoryReview", &intern.id, &week.to_string()]);
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Storage unavailable"))?;
        let inserted=db.execute("INSERT OR IGNORE INTO intern_events VALUES(?1,?2,'','memoryReview',?3,0)",
            params![id,intern.id,"Weekly memory review. Use guide/memory.md. Review recent completed work and sourced corrections, update the memory index, and save a reusable skill only for a verified repeatable method. Keep scope and identity unchanged. No peer requests, external actions or delegation. Acknowledge when finished."])?;
        if inserted > 0 {
            self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::{command, create};
    #[test]
    fn opt_in_review_is_idempotent_and_consultation_cannot_loop() {
        let dir = tempfile::tempdir().unwrap();
        let s = Interns::open(dir.path(), "local").unwrap();
        for id in ["a", "b"] {
            create(&s, id);
        }
        let configure = |id: &str, peer: &str, c: &str| {
            let mut config = s.get(id).unwrap().config;
            config.weekly_review = true;
            config.collaborators = vec![peer.into()];
            s.command(command(id, c, InternAction::Configure { config }))
                .unwrap();
        };
        s.queue_review(&s.get("a").unwrap(), 0).unwrap();
        assert!(s.events("a").unwrap().is_empty());
        configure("a", "b", "allow-a");
        assert!(s.shared_files("a", "b", None).is_err());
        configure("b", "a", "allow-b");
        assert!(s.shared_files("a", "b", Some("USER.md")).is_err());
        assert!(s.shared_files("a", "b", Some("shared/../USER.md")).is_err());
        s.command(command(
            "b",
            "publish",
            InternAction::WriteFile {
                path: "shared/offer.md".into(),
                content: "teams".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
        assert_eq!(
            s.shared_files("a", "b", Some("shared/offer.md")).unwrap()["content"],
            "teams"
        );
        let a = s.get("a").unwrap();
        for time in [1, 2, 3] {
            s.queue_review(&a, time).unwrap();
        }
        assert_eq!(
            s.events("a")
                .unwrap()
                .iter()
                .filter(|e| e.kind == "memoryReview")
                .count(),
            1
        );
        s.capture_request(&a.coordinator_chat_id, "one", "Check with B")
            .unwrap();
        let send = |from: &str, to: &str, kind: &str, id: &str| {
            let source_id = s
                .events(from)
                .unwrap()
                .into_iter()
                .find(|e| e.kind == kind)
                .unwrap()
                .id;
            s.command(command(
                from,
                id,
                InternAction::Consult {
                    peer: to.into(),
                    source_id,
                    text: "findings".into(),
                },
            ))
        };
        send("a", "b", "ownerRequest", "ask").unwrap();
        assert!(send("a", "b", "ownerRequest", "duplicate").is_err());
        send("b", "a", "consultation", "answer").unwrap();
        assert!(send("a", "b", "consultationReply", "loop").is_err());
        configure("a", "c", "revoke");
        assert!(s.shared_files("a", "b", Some("shared/offer.md")).is_err());
    }
}
