use serde_json::{Value, json};

/// Let Slack translate standard Markdown to native blocks. Keep a non-mrkdwn
/// fallback for notifications and screen readers, including on chat.update.
pub(super) fn reply(mut body: Value, text: &str) -> Value {
    let text = compact(text);
    body["text"] = json!(super::links::escape(&text));
    body["mrkdwn"] = json!(false);
    body["unfurl_links"] = json!(false);
    body["unfurl_media"] = json!(false);
    // Never pass Slack's special mention syntax through from agent output.
    let markdown = text
        .replace("<!", "&lt;!")
        .replace("<@", "&lt;@")
        .replace("<#", "&lt;#");
    // Slack caps markdown blocks at 12,000 characters per message. A long
    // mirror can exceed that after its truncation notice; keep the full text.
    if !markdown.is_empty() && markdown.chars().count() <= 12_000 {
        body["blocks"] = json!([{"type":"markdown", "text":markdown}]);
    }
    body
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
    fn native_markdown_preserves_code_and_suppresses_pings() {
        let body = reply(
            json!({"ts":"123"}),
            "\n**Done**\n\n\n- [PR](https://example.org)\n```rs\n  a < b\n\n\n```\n<!channel> <@U1>\n\n",
        );
        assert_eq!(body["ts"], "123");
        assert_eq!(body["blocks"][0]["type"], "markdown");
        assert_eq!(
            body["blocks"][0]["text"],
            "**Done**\n\n- [PR](https://example.org)\n```rs\n  a < b\n\n\n```\n&lt;!channel> &lt;@U1>"
        );
        assert_eq!(body["mrkdwn"], false);
        assert!(body["text"].as_str().unwrap().contains("&lt;!channel&gt;"));
    }

    #[test]
    fn long_mirrors_keep_their_fallback() {
        let text = "a".repeat(12_001);
        let body = reply(json!({}), &text);
        assert!(body.get("blocks").is_none());
        assert_eq!(body["text"], text);
    }
}
