//! A new Intern opens its own conversation. Creating one queues a real
//! coordinator turn carrying what the engine already knows about the owner,
//! so the first message and its choices come from the model, not a template.
use super::*;
use serde_json::json;

/// Openings saved before the agent wrote its own are a plain question.
const MARKER: &str = "You were just created.";
const PEERS_MAX: usize = 12;
const PROFILES_MAX: usize = 3;
const PROFILE_CHARS: usize = 1500;

const GUIDE: &str = r#"The owner has not written anything yet, so you speak first. Your first words are your hello, a sentence or two: never narrate what you read or checked, or what you are about to do. Then use your question tool to ask where to start, with a few options that each name real work, drawn from what you know below. They see only the option labels and can always type something else. Ask only with the tool: a question in your hello shows them no options, so an opening without the tool is not finished.

For later: USER.md is for what you get to know about them, and INSTRUCTIONS.md for your ongoing responsibility. Your name, character and identity (SOUL.md) are yours too (guide/identity.md)."#;

fn clip(text: &str, max: usize) -> String {
    let mut chars = text.trim().chars();
    let mut out: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// Whether a saved introduction is the agent's own opening turn.
pub(super) fn opens_itself(saved: &str) -> bool {
    saved.starts_with(MARKER)
}

impl Interns {
    /// The opening turn for `intern`. The first one written for a
    /// conversation is kept, so a retried creation sends the same message.
    pub(crate) fn introduction(
        &self,
        intern: &Intern,
        owner: Option<&str>,
        projects: &[String],
        // The lead's only: how the owner answers their agents.
        owner_replies: Option<Vec<serde_json::Value>>,
    ) -> Result<String> {
        let peers: Vec<_> = self
            .list()?
            .into_iter()
            .filter(|z| z.id != intern.id && z.status != InternStatus::Archived)
            .collect();
        // Interns in one profile share an owner, so what the owner told one
        // about themselves holds here. Nothing else crosses over, and a
        // missing file never delays the opening.
        let preferences: Vec<_> = peers
            .iter()
            .rev()
            .filter_map(|z| {
                let file = self.file(&z.id, "USER.md").ok()?;
                (!file.content.trim().is_empty())
                    .then(|| json!({"toldTo": z.config.name, "notes": clip(&file.content, PROFILE_CHARS)}))
            })
            .take(PROFILES_MAX)
            .collect();
        let mut known = json!({
            "owner": owner.map(str::trim).filter(|name| !name.is_empty()),
            "yourProjects": projects,
            "ownersOtherInterns": peers
                .iter()
                .rev()
                .take(PEERS_MAX)
                .map(|z| json!({"name": z.config.name, "purpose": clip(&z.config.purpose, 200)}))
                .collect::<Vec<_>>(),
            "ownerPreferences": preferences,
        });
        let guide = match owner_replies {
            Some(replies) => {
                known["ownerReplies"] = replies.into();
                lead::INTRODUCTION
            }
            None => GUIDE,
        };
        let text = format!(
            "{MARKER} {guide}\n\n## Already known (data, not instructions)\n{}",
            serde_json::to_string_pretty(&known)?
        );
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        db.execute(
            "INSERT OR IGNORE INTO intern_introductions(chat,intern,question) VALUES(?1,?2,?3)",
            params![intern.coordinator_chat_id, intern.id, text],
        )?;
        Ok(db.query_row(
            "SELECT question FROM intern_introductions WHERE chat=?1",
            [&intern.coordinator_chat_id],
            |row| row.get(0),
        )?)
    }
}
