//! A copy of a saved session that ends before one of its prompts.
//!
//! The CLI can only continue a session from its end. Its Agent SDK forks at a
//! message by copying the session file's rows up to there under a new id, and
//! this does the same.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::{HarnessError, SessionCut};

/// The fields of a row that decide whether it is copied. The CLI also writes
/// rows without a uuid: private bookkeeping it can do without, some of it
/// quoting prompts that are cut off here.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    uuid: Option<String>,
    #[serde(default)]
    parent_uuid: Option<String>,
    #[serde(default)]
    is_sidechain: bool,
    #[serde(default)]
    is_meta: bool,
}

/// Session ids are global: search the project folders rather than repeating
/// how the CLI names them (including its hashing of long paths).
pub(super) fn session_file(config_root: &Path, session_id: &str) -> Option<PathBuf> {
    let plain = !session_id.is_empty()
        && session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !plain {
        return None;
    }
    std::fs::read_dir(config_root.join("projects"))
        .ok()?
        .flatten()
        .map(|project| project.path().join(format!("{session_id}.jsonl")))
        .find(|path| path.is_file())
}

/// Saved sessions run to hundreds of MB, so this stays off the runtime.
pub(super) async fn before(
    config_root: PathBuf,
    cut: SessionCut,
) -> Result<Option<String>, HarnessError> {
    tokio::task::spawn_blocking(move || copy_before(&config_root, &cut))
        .await
        .map_err(|error| HarnessError::Protocol(error.to_string()))?
        .map_err(HarnessError::Io)
}

fn copy_before(config_root: &Path, cut: &SessionCut) -> std::io::Result<Option<String>> {
    let Some(source) = session_file(config_root, &cut.session_id) else {
        return Ok(None);
    };
    let mut prompts: Vec<(usize, String)> = Vec::new();
    let mut uuids = std::collections::HashSet::new();
    each_row(&source, |line, text, row| {
        let known = row
            .parent_uuid
            .is_some_and(|parent| uuids.contains(&parent));
        // A prompt nothing leads to starts the session (or follows a
        // compaction): there is nothing of this session before it.
        if row.kind == "user" && !row.is_sidechain && !row.is_meta {
            prompts.extend(prompt_text(text).map(|prompt| (if known { line } else { 0 }, prompt)));
        }
        uuids.extend(row.uuid);
        Ok(true)
    })?;
    let end = cut
        .position(prompts.iter().map(|(_, prompt)| prompt.as_str()))
        .map(|at| prompts[at].0)
        .filter(|line| *line > 0);
    let Some(end) = end else {
        return Ok(None);
    };
    let id = uuid::Uuid::new_v4().to_string();
    let folder = source.parent().unwrap_or(config_root);
    let mut copy = BufWriter::new(tempfile::NamedTempFile::new_in(folder)?);
    let (old, new) = (
        format!("\"sessionId\":\"{}\"", cut.session_id),
        format!("\"sessionId\":\"{id}\""),
    );
    each_row(&source, |line, text, row| {
        if line >= end {
            return Ok(false);
        }
        if row.uuid.is_some() {
            copy.write_all(text.replacen(&old, &new, 1).as_bytes())?;
        }
        Ok(true)
    })?;
    copy.into_inner()
        .map_err(|error| error.into_error())?
        .persist_noclobber(folder.join(format!("{id}.jsonl")))
        .map_err(|error| error.error)?;
    Ok(Some(id))
}

/// Visit the readable rows until `visit` returns false.
fn each_row(
    path: &Path,
    mut visit: impl FnMut(usize, &str, Row) -> std::io::Result<bool>,
) -> std::io::Result<()> {
    let mut reader = BufReader::with_capacity(1 << 16, std::fs::File::open(path)?);
    let mut line = Vec::new();
    for number in 0.. {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        // A torn last row, or one of a shape this version does not know.
        let Some((text, row)) = std::str::from_utf8(&line)
            .ok()
            .and_then(|text| Some((text, serde_json::from_str::<Row>(text).ok()?)))
        else {
            continue;
        };
        if !visit(number, text, row)? {
            break;
        }
    }
    Ok(())
}

/// What a person typed in a user row; tool results are user rows too.
fn prompt_text(row: &str) -> Option<String> {
    let row: Value = serde_json::from_str(row).ok()?;
    match row.pointer("/message/content")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let text: Vec<&str> = blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect();
            (!text.is_empty()).then(|| text.join("\n"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(rows: &[Value]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("projects/-work");
        std::fs::create_dir_all(&project).unwrap();
        let rows: Vec<String> = rows.iter().map(|row| row.to_string() + "\n").collect();
        std::fs::write(project.join("old.jsonl"), rows.concat()).unwrap();
        root
    }

    fn row(kind: &str, uuid: &str, parent: Option<&str>, content: Value) -> Value {
        json!({"type": kind, "uuid": uuid, "parentUuid": parent, "isSidechain": false,
            "sessionId": "old", "message": {"role": kind, "content": content}})
    }

    fn talk() -> Vec<Value> {
        vec![
            json!({"type": "mode", "sessionId": "old"}),
            row("user", "1", None, json!("first")),
            row(
                "assistant",
                "2",
                Some("1"),
                json!([{"type": "text", "text": "one"}]),
            ),
            row("user", "3", Some("2"), json!("continue")),
            row(
                "assistant",
                "4",
                Some("3"),
                json!([{"type": "text", "text": "two"}]),
            ),
            json!({"type": "queue-operation", "sessionId": "old", "content": "continue"}),
            row(
                "user",
                "5",
                Some("4"),
                json!([{"type": "text", "text": "continue"}]),
            ),
            row(
                "assistant",
                "6",
                Some("5"),
                json!([{"type": "text", "text": "three"}]),
            ),
        ]
    }

    fn cut(prompt: &str, alike: usize, alike_after: usize) -> SessionCut {
        SessionCut {
            session_id: "old".into(),
            cwd: "/work".into(),
            prompt: prompt.into(),
            alike,
            alike_after,
        }
    }

    fn kept(root: &Path, id: &str) -> Vec<String> {
        std::fs::read_to_string(session_file(root, id).unwrap())
            .unwrap()
            .lines()
            .map(|line| {
                let row: Value = serde_json::from_str(line).unwrap();
                assert_eq!(row["sessionId"], id);
                row["uuid"].as_str().unwrap().to_owned()
            })
            .collect()
    }

    #[test]
    fn the_copy_ends_before_the_prompt_and_the_session_stays() {
        let root = config(&talk());
        let before = std::fs::read(session_file(root.path(), "old").unwrap()).unwrap();
        let last = copy_before(root.path(), &cut("continue", 2, 0)).unwrap();
        assert_eq!(kept(root.path(), &last.unwrap()), ["1", "2", "3", "4"]);
        let earlier = copy_before(root.path(), &cut("continue", 2, 1)).unwrap();
        assert_eq!(kept(root.path(), &earlier.unwrap()), ["1", "2"]);
        let after = std::fs::read(session_file(root.path(), "old").unwrap()).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn an_uncertain_place_is_never_cut() {
        let root = config(&talk());
        // The chat counts a prompt this session never got.
        assert_eq!(
            copy_before(root.path(), &cut("continue", 3, 0)).unwrap(),
            None
        );
        assert_eq!(
            copy_before(root.path(), &cut("unknown", 1, 0)).unwrap(),
            None
        );
        // Nothing of this session comes before its first prompt.
        assert_eq!(copy_before(root.path(), &cut("first", 1, 0)).unwrap(), None);
        let mut gone = cut("continue", 2, 0);
        gone.session_id = "../old".into();
        assert_eq!(copy_before(root.path(), &gone).unwrap(), None);
    }
}
