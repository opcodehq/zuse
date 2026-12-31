//! The pictures a chat's agent made since a person last wrote to it. They are
//! copied beside the attachments: clients can read them there, and a later
//! screenshot saved over the same file doesn't change a card.
use super::*;
use crate::Uploads;
use zuse_model::{MessagePart, MessageRole, SessionMessageEntry};
use zuse_protocol::presentation::intern_message;

const PER_CHAT: usize = 12;
const MAX_BYTES: u64 = 8 * 1024 * 1024;

fn root(uploads: &Uploads) -> PathBuf {
    uploads.dir().join("lead")
}

/// Files the agent showed, made or looked at, oldest first, each once.
fn candidates(
    entries: &[SessionMessageEntry],
    cwd: Option<&Path>,
    uploads: &Uploads,
) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = vec![];
    let work = entries.iter().rev().take_while(|entry| {
        entry.role != MessageRole::User
            || !person::typed(&entry.parts)
                .is_some_and(|text| intern_message::written_by_person(&entry.id, &text))
    });
    for part in work.flat_map(|entry| entry.parts.iter().rev()) {
        let paths = match part {
            MessagePart::Image { path, .. } => vec![PathBuf::from(path)],
            MessagePart::Visual { id, .. } => {
                let mut assets = uploads.visual_asset_files(id);
                assets.reverse();
                assets
            }
            MessagePart::Tool {
                call: zuse_protocol::ToolCall::ReadFile { path },
                is_error: false,
                ..
            } => vec![PathBuf::from(path)],
            _ => vec![],
        };
        for path in paths {
            let picture = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ["png", "jpg", "jpeg", "webp", "gif"]
                        .iter()
                        .any(|known| ext.eq_ignore_ascii_case(known))
                });
            // A network path reaches out to that host just by being opened.
            let text = path.to_string_lossy();
            if !picture || text.starts_with(r"\\") || text.starts_with("//") {
                continue;
            }
            let path = match cwd {
                Some(cwd) if path.is_relative() => cwd.join(path),
                _ => path,
            };
            if path.is_absolute() && !found.contains(&path) {
                found.push(path);
            }
        }
        if found.len() >= PER_CHAT {
            break;
        }
    }
    found.truncate(PER_CHAT);
    found.reverse();
    found
}

/// Copies the pictures of a stop into the case's own folder. One that is
/// gone, too large or no picture is left out.
pub(super) fn keep(
    entries: &[SessionMessageEntry],
    cwd: Option<&Path>,
    uploads: &Uploads,
    case: &str,
) -> Vec<LeadImage> {
    let folder = root(uploads).join(case);
    let copy = |at: usize, source: &Path| -> Option<LeadImage> {
        let file = std::fs::metadata(source).ok()?;
        if !file.is_file() || file.len() > MAX_BYTES {
            return None;
        }
        let bytes = std::fs::read(source).ok()?;
        let (ext, _) = crate::uploads::raster_signature(&bytes)?;
        std::fs::create_dir_all(&folder).ok()?;
        let target = folder.join(format!("{at}.{ext}"));
        std::fs::write(&target, bytes).ok()?;
        Some(LeadImage {
            name: one_line(&source.file_stem()?.to_string_lossy(), 60),
            path: target.to_string_lossy().into_owned(),
            reply: None,
        })
    };
    candidates(entries, cwd, uploads)
        .iter()
        .enumerate()
        .filter_map(|(at, source)| copy(at, source))
        .collect()
}

/// Removes the folders of cases that are no longer kept.
pub(super) fn sweep(uploads: &Uploads, kept: &std::collections::HashSet<String>) {
    for folder in std::fs::read_dir(root(uploads))
        .into_iter()
        .flatten()
        .flatten()
    {
        if !kept.contains(&*folder.file_name().to_string_lossy()) {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}
