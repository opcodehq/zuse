use serde_json::{Value, json};

/// Let Slack translate standard Markdown to native blocks. Keep a non-mrkdwn
/// fallback for notifications and screen readers, including on chat.update.
pub(super) fn reply(body: Value, text: &str) -> Value {
    reply_with_mentions(body, text, text)
}

/// Like [`reply`], but uses `fallback` for the plain-text notification fallback
/// (keeping human-readable `@Name`) and `markdown` for the native Markdown block
/// (preserving resolved `<@U…>` / `<@W…>` user mentions while suppressing
/// broadcasts like `<!channel>` and channel links like `<#C…>`).
pub(super) fn reply_with_mentions(mut body: Value, fallback: &str, markdown: &str) -> Value {
    let fallback = compact(fallback);
    body["text"] = json!(super::links::escape(&fallback));
    body["mrkdwn"] = json!(false);
    body["unfurl_links"] = json!(false);
    body["unfurl_media"] = json!(false);
    let markdown = sanitize_markdown(&compact(markdown));
    // Slack caps markdown blocks at 12,000 characters per message. A long
    // mirror can exceed that after its truncation notice; keep the full text.
    if !markdown.is_empty() && markdown.chars().count() <= 12_000 {
        body["blocks"] = json!([{"type":"markdown", "text":markdown}]);
    }
    body
}

/// Suppress Slack broadcast (`<!channel>`, `<!here>`, `<!subteam^…>`) and
/// channel (`<#C…>`) tokens, while allowing valid user mentions (`<@U…>`, `<@W…>`).
fn sanitize_markdown(text: &str) -> String {
    let text = text.replace("<!", "&lt;!").replace("<#", "&lt;#");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(pos) = rest.find("<@") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 2..];
        if let Some(close) = after.find('>') {
            let id = &after[..close];
            if valid_user_mention_id(id) {
                out.push_str("<@");
                out.push_str(id);
                out.push('>');
                rest = &after[close + 1..];
                continue;
            }
        }
        out.push_str("&lt;@");
        rest = after;
    }
    out.push_str(rest);
    out
}

fn valid_user_mention_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() >= 2
        && bytes.len() <= 64
        && matches!(bytes[0], b'U' | b'W')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}

fn compact(text: &str) -> String {
    let mut lines = Vec::new();
    let mut fence: Option<&str> = None;
    let mut blank = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(marker) = fence {
            lines.push(line);
            if trimmed.starts_with(marker)
                && trimmed
                    .trim_end()
                    .trim_end_matches(marker.as_bytes()[0] as char)
                    .is_empty()
            {
                fence = None;
            }
            continue;
        }
        if trimmed.is_empty() {
            blank = true;
            continue;
        }
        if blank && !lines.is_empty() {
            lines.push("");
        }
        blank = false;
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let len = trimmed.len()
                - trimmed
                    .trim_start_matches(trimmed.as_bytes()[0] as char)
                    .len();
            fence = Some(&trimmed[..len]);
        }
        lines.push(line);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_markdown_preserves_code_and_user_mentions_while_suppressing_broadcasts() {
        let body = reply(
            json!({"ts":"123"}),
            "\n**Done**\n\n\n- [PR](https://example.org)\n```rs\n  a < b\n\n\n```\n<!channel> <#C1> <@U1> <@bad id>\n\n",
        );
        assert_eq!(body["ts"], "123");
        assert_eq!(body["blocks"][0]["type"], "markdown");
        assert_eq!(
            body["blocks"][0]["text"],
            "**Done**\n\n- [PR](https://example.org)\n```rs\n  a < b\n\n\n```\n&lt;!channel> &lt;#C1> <@U1> &lt;@bad id>"
        );
        assert_eq!(body["mrkdwn"], false);
        assert!(body["text"].as_str().unwrap().contains("&lt;!channel&gt;"));
    }

    #[test]
    fn reply_with_mentions_keeps_readable_fallback_and_resolved_markdown() {
        let body = reply_with_mentions(
            json!({"channel":"C1"}),
            "hey @Diogo Costa and @Volodymyr",
            "hey <@U01DIOGO> and <@U02VOLODYMYR>",
        );
        assert_eq!(body["text"], "hey @Diogo Costa and @Volodymyr");
        assert_eq!(
            body["blocks"][0]["text"],
            "hey <@U01DIOGO> and <@U02VOLODYMYR>"
        );
    }

    #[test]
    fn long_mirrors_keep_their_fallback() {
        let text = "a".repeat(12_001);
        let body = reply(json!({}), &text);
        assert!(body.get("blocks").is_none());
        assert_eq!(body["text"], text);
    }
}
