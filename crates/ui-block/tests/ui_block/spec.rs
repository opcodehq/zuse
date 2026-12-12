//! Parsing, resolution and validation fixtures, ported from the reference
//! test suites plus extra coverage for syntax errors and error quality.

use crate::common::{ok, rejects};

// ─── Normalization ──────────────────────────────────────────────────────────

// ─── Reference fixtures ─────────────────────────────────────────────────────

#[test]
fn rejects_exponential_reference_expansion_before_materializing_it() {
    let mut parts = vec![r#"leaf = Text("hi")"#.to_string()];
    for index in 0..30 {
        let previous = if index == 0 {
            "leaf".to_string()
        } else {
            format!("node{}", index - 1)
        };
        parts.push(format!("node{index} = Card([{previous}, {previous}])"));
    }
    parts.push("root = Card([node29])".into());
    rejects(&parts.join("\n"), "too complex");
}

// ─── Forms and layout ───────────────────────────────────────────────────────

// ─── Native render tree ─────────────────────────────────────────────────────

#[test]
fn rejects_executable_and_malformed_content_before_returning_a_tree() {
    rejects(r#"root = eval("secret")"#, "Unknown component eval");
    rejects(r#"root = Slider("x", "X", 10, 1)"#, "inside a Form");
    rejects(
        r#"root = Form([Slider("x", "X", 10, 1)])"#,
        "min must be below max",
    );
}

#[test]
fn renderer_fixtures_parse() {
    for spec in [
        r#"root = DonutChart("Spend", [{label: "Model A", value: 80}, {label: "Model B", value: 20}], "USD")"#,
        r#"root = DonutChart("Spend", [{label: "No requests", value: 0}])"#,
        r#"root = Card([Grid([Stat("Tests", "428", "All passing"), Progress("Complete", 80)], 2), Table(["File", "Status"], [["app.ts", "passed"]]), Badge("Ready", "good")], "Build health")"#,
        r#"root = BarChart("Change", [{label: "Build", value: -3}, {label: "Tests", value: 2}, {label: "Lint", value: 0}], "s")"#,
        r#"root = LineChart("Latency", [{label: "Mon", value: 12}, {label: "Tue", value: 9}], "ms")"#,
        r#"root = Text("<img src=x onerror=alert(1)>")"#,
        r#"root = FollowUps([{label: "Run tests", prompt: "Run the full test suite."}])"#,
        "root = Card([plan, risk, views])\nplan = Steps([{label: \"Build\", status: \"done\"}, {label: \"Test\", status: \"active\", detail: \"3 of 5\"}, {label: \"Ship\", status: \"pending\"}])\nrisk = Callout(\"Migrations lock the users table.\", \"warn\", \"Heads up\")\nviews = Tabs([{label: \"Before\", content: Text(\"Old flow\")}, {label: \"After\", content: Text(\"New flow\")}])",
        r#"root = Flow([{label: "Desktop app"}, {label: "Zuse", detail: "Orchestrates", highlight: true}, {label: "Cloud computers"}], "Conceptual integration")"#,
    ] {
        ok(spec);
    }
    rejects(r#"root = Missing("legacy")"#, "Unknown component Missing");
}

// ─── Syntax ─────────────────────────────────────────────────────────────────

// ─── Serde ──────────────────────────────────────────────────────────────────
