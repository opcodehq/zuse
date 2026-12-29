//! What a person may change about a review they are writing. Repeating a
//! change does nothing, so a client that lost the answer can ask again.
use super::{
    other,
    store::{Draft, Saved},
};
use crate::EngineError;
use zuse_protocol::pull_request_review::{DraftPlace, ReviewDraft, TEXT_LIMIT};

impl Saved {
    /// Write a comment or a reply, or place it anew.
    pub fn write(&mut self, draft: Draft) -> Result<(), EngineError> {
        let id = &draft.id;
        if id.is_empty() || id.len() > 200 {
            return Err(other("A comment needs an id."));
        }
        // A late retry of one that was sent or removed since.
        if self.gone.contains(id) {
            return Ok(());
        }
        fits(&draft.body)?;
        let known = self.drafts.iter().position(|known| known.id == draft.id);
        match known {
            Some(ix) if self.drafts[ix] == draft => return Ok(()),
            Some(ix) => {
                self.unlocked(&draft.id)?;
                self.drafts[ix] = draft;
            }
            None => self.drafts.push(draft),
        }
        self.touch();
        Ok(())
    }

    /// Change a comment's text. One that was sent or removed stays gone, and
    /// says so: whoever typed this must not believe it was kept.
    pub fn reword(&mut self, id: &str, body: String) -> Result<(), EngineError> {
        let Some(ix) = self.drafts.iter().position(|draft| draft.id == id) else {
            return Err(other("This comment was sent or deleted in another window."));
        };
        if self.drafts[ix].body != body {
            self.unlocked(id)?;
            fits(&body)?;
            self.drafts[ix].body = body;
            self.touch();
        }
        Ok(())
    }

    pub fn discard(&mut self, id: &str) -> Result<(), EngineError> {
        self.unlocked(id)?;
        self.remove(id);
        self.touch();
        Ok(())
    }

    /// Keep a comment by quoting it, with the code it is about, in the summary.
    pub fn move_to_summary(&mut self, id: &str) -> Result<(), EngineError> {
        let Some(draft) = self.drafts.iter().find(|draft| draft.id == id) else {
            return Ok(());
        };
        let mut summary = self.summary.trim_end().to_owned();
        if !summary.is_empty() {
            summary += "\n\n";
        }
        summary += &quoted(&draft.view());
        self.unlocked(id)?;
        self.summarize(summary)?;
        self.remove(id);
        Ok(())
    }

    pub fn summarize(&mut self, body: String) -> Result<(), EngineError> {
        if self.summary != body {
            if self.sending_review() {
                return Err(other("This review is being sent."));
            }
            fits(&body)?;
            self.summary = body;
            self.touch();
        }
        Ok(())
    }

    fn unlocked(&self, id: &str) -> Result<(), EngineError> {
        if self.is_sending(id) {
            return Err(other("This comment is being sent."));
        }
        Ok(())
    }
}

fn fits(text: &str) -> Result<(), EngineError> {
    if text.len() > TEXT_LIMIT {
        return Err(other("That's longer than GitHub accepts."));
    }
    Ok(())
}

fn quoted(draft: &ReviewDraft) -> String {
    let body = draft.body.trim();
    let DraftPlace::Lines(lines) = &draft.place else {
        return body.to_owned();
    };
    let at = if lines.start_line < lines.line {
        format!("{}-{}", lines.start_line, lines.line)
    } else {
        lines.line.to_string()
    };
    if lines.code.is_empty() {
        return format!("`{}:{at}`\n\n{body}", lines.path);
    }
    // Longer than any fence in the code itself.
    let ticks = lines.code.split(|c| c != '`').map(str::len).max();
    let fence = "`".repeat(ticks.unwrap_or_default().max(2) + 1);
    format!(
        "`{}:{at}`\n{fence}\n{}\n{fence}\n{body}",
        lines.path, lines.code
    )
}
