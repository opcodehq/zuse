//! Every catalogue limit at its boundary: the largest accepted value passes
//! and one past it fails.

use crate::common::{ok, rejects};

// ─── Expansion bounds ───────────────────────────────────────────────────────

#[test]
fn expansion_allows_depth_48_but_not_49() {
    // 22 Cards (2 levels each) around Tabs whose deepest string sits at +4.
    let tabs = r#"Tabs([{label: "a", content: Text("x")}, {label: "b", content: Text("y")}])"#;
    let mut deep = tabs.to_string();
    for _ in 0..22 {
        deep = format!("Card([{deep}])");
    }
    ok(&format!("root = {deep}"));

    let mut too_deep = r#"Text("x")"#.to_string();
    for _ in 0..24 {
        too_deep = format!("Card([{too_deep}])");
    }
    rejects(&format!("root = {too_deep}"), "too complex");
}
