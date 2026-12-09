//! The note Claude Code adds after every image the model reads, so it can map
//! coordinates back to the full-size file. It rides a user frame but is the
//! CLI talking to the model, never a person: older subagent transcripts
//! stored it as a user message, and a pane full of these read as one prompt
//! sent over and over.

/// Whether `text` is exactly one such note. Matches every spelling the CLI
/// ships (2.1.314): `[Image source: <path>]`, `[Image: source: <path>]`,
/// `[Image: original WxH, displayed at WxH. Multiply coordinates by N to map
/// to original image.]`, and the last two joined by `, `.
pub fn is_image_note(text: &str) -> bool {
    let text = text.trim();
    if text.contains('\n') || !text.ends_with(']') {
        return false;
    }
    if text.starts_with("[Image source: ") {
        return true;
    }
    let Some(body) = text.strip_prefix("[Image: ") else {
        return false;
    };
    body.starts_with("source: ")
        || (body.starts_with("original ")
            && body.contains(", displayed at ")
            && body.ends_with(" to map to original image.]"))
}
