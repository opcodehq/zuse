use zuse_syntax::{HighlightRequest, highlight};

#[test]
fn every_span_is_valid_and_non_overlapping_for_incomplete_unicode() {
    let source = "fn café(value: &str) {\n let text = r#\"héllo\nworld\"#;\n if value {";
    let document = highlight(HighlightRequest {
        source,
        path: Some("broken.rs"),
        fence_tag: None,
    })
    .unwrap();
    for (line, spans) in source.lines().zip(document.lines) {
        assert!(
            spans
                .windows(2)
                .all(|pair| pair[0].range.end <= pair[1].range.start)
        );
        for span in spans {
            assert!(line.is_char_boundary(span.range.start));
            assert!(line.is_char_boundary(span.range.end));
        }
    }
}
