//! Source check: only [`super::transitions`] writes a message's state, and
//! every state has exactly one function that writes it.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
use syn::visit::Visit;

/// This file, which names what it looks for.
const LINT: &str = "runtime/messages/writers_lint.rs";
const TABLES: [&str; 2] = [
    "zuse_rust_task_command_queue",
    "zuse_rust_task_command_execution",
];

/// `(table, state)` this SQL writes: `state=…` in an UPDATE's SET, or the
/// `state` column of an INSERT. `?` when the state is a parameter.
fn writes(sql: &str) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    for table in TABLES {
        for (verb, insert) in [("UPDATE ", false), ("INSERT INTO ", true)] {
            for (at, _) in sql.match_indices(&format!("{verb}{table}")) {
                let rest = &sql[at + verb.len() + table.len()..];
                let quoted = |text: &str| {
                    text.split('\'')
                        .nth(1)
                        .filter(|_| text.starts_with('\''))
                        .unwrap_or("?")
                        .to_owned()
                };
                if insert {
                    let columns = rest.split(')').next().unwrap_or_default();
                    if columns
                        .split(['(', ','])
                        .any(|column| column.trim() == "state")
                    {
                        let state = ["'queued'", "'claimed'", "'deleted'"]
                            .into_iter()
                            .find(|s| rest.contains(s));
                        found.push((
                            table,
                            state.map_or("?".into(), |s| s.trim_matches('\'').into()),
                        ));
                    }
                } else if let Some((_, set)) = rest.split_once("SET") {
                    let set = set.split(" WHERE ").next().unwrap_or_default();
                    for (at, _) in set.match_indices("state=") {
                        let before = set[..at].chars().next_back();
                        if before.is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_' && c != '.')
                        {
                            found.push((table, quoted(&set[at + "state=".len()..])));
                        }
                    }
                }
            }
        }
    }
    found
}

#[derive(Default)]
struct Writers {
    function: String,
    found: Vec<(String, &'static str, String)>,
}
pub(super) fn test_only(attrs: &[syn::Attribute]) -> bool {
    use syn::__private::ToTokens;
    attrs.iter().any(|a| {
        let text = a.to_token_stream().to_string();
        text.contains("test") && !text.contains("not")
    })
}
impl<'a> Visit<'a> for Writers {
    fn visit_item_mod(&mut self, item: &'a syn::ItemMod) {
        if !test_only(&item.attrs) {
            syn::visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_impl(&mut self, item: &'a syn::ItemImpl) {
        if !test_only(&item.attrs) {
            syn::visit::visit_item_impl(self, item);
        }
    }
    fn visit_item_const(&mut self, item: &'a syn::ItemConst) {
        let outer = std::mem::replace(&mut self.function, item.ident.to_string());
        syn::visit::visit_item_const(self, item);
        self.function = outer;
    }
    fn visit_item_fn(&mut self, item: &'a syn::ItemFn) {
        if !test_only(&item.attrs) {
            let outer = std::mem::replace(&mut self.function, item.sig.ident.to_string());
            syn::visit::visit_item_fn(self, item);
            self.function = outer;
        }
    }
    fn visit_macro(&mut self, item: &'a syn::Macro) {
        self.tokens(item.tokens.clone());
    }
    fn visit_lit_str(&mut self, literal: &'a syn::LitStr) {
        self.literal(&literal.value());
    }
}
impl Writers {
    fn literal(&mut self, text: &str) {
        for (table, state) in writes(text) {
            self.found.push((self.function.clone(), table, state));
        }
    }
    fn tokens(&mut self, tokens: proc_macro2::TokenStream) {
        for token in tokens {
            match token {
                proc_macro2::TokenTree::Group(group) => self.tokens(group.stream()),
                token @ proc_macro2::TokenTree::Literal(_) => {
                    if let Ok(text) = syn::parse2::<syn::LitStr>(token.into()) {
                        self.literal(&text.value());
                    }
                }
                _ => {}
            }
        }
    }
}

pub(super) fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if name == "tests" || name.ends_with("tests.rs") {
            continue;
        }
        if path.is_dir() {
            sources(&path, out);
        } else if name.ends_with(".rs") {
            out.push(path);
        }
    }
}

#[test]
fn each_message_transition_has_exactly_one_writer() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    assert!(paths.len() > 100, "found only {} sources", paths.len());
    let mut elsewhere = BTreeSet::new();
    let mut writers: BTreeMap<(&str, String), BTreeSet<String>> = BTreeMap::new();
    for path in paths {
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        let mut seen = Writers::default();
        seen.visit_file(&syn::parse_file(&std::fs::read_to_string(&path).unwrap()).unwrap());
        for (function, table, state) in seen.found {
            if file == "runtime/messages/transitions.rs" {
                let table = table.rsplit('_').next().unwrap();
                writers.entry((table, state)).or_default().insert(function);
            } else {
                elsewhere.insert(format!("{file}: {function} writes {table}.state"));
            }
        }
    }
    assert!(
        elsewhere.is_empty(),
        "a message's state is written only by runtime/messages/transitions.rs: {elsewhere:#?}"
    );
    let expected: &[(&str, &str, &[&str])] = &[
        // Accepted: it waits, or was sealed at once, or came back.
        (
            "queue",
            "queued",
            &["carried_back_tx", "retry_tx", "taken_back_tx", "waiting_tx"],
        ),
        (
            "queue",
            "claimed",
            &[
                "self_started_tx",
                "sent_at_once_tx",
                "sent_tx",
                "started_after_all_tx",
            ],
        ),
        ("queue", "carried", &["carry_tx"]),
        (
            "queue",
            "deleted",
            &[
                "carried_away_tx",
                "deleted_tx",
                "remove_tx",
                "tombstone_tx",
                "withdraw_tx",
            ],
        ),
        ("execution", "queued", &["attempt_tx"]),
        (
            "execution",
            "cancelled",
            &[
                "cancel_tx",
                "deleted_tx",
                "started_after_all_tx",
                "taken_back_tx",
                "too_old_tx",
            ],
        ),
        // The computer's answer and its reports carry the state they name, and
        // a turn it started itself begins where it says it is.
        (
            "execution",
            "?",
            &["delivered_tx", "report_tx", "self_started_tx"],
        ),
        (
            "execution",
            "outcome-unknown",
            &["INTERRUPTED", "STOPS", "too_old_tx"],
        ),
        (
            "execution",
            "failed",
            &["lost_tx", "too_old_tx", "unsendable_tx"],
        ),
    ];
    let expected: BTreeMap<(&str, String), BTreeSet<String>> = expected
        .iter()
        .map(|(table, state, functions)| {
            let functions = functions.iter().map(|f| f.to_string()).collect();
            ((*table, state.to_string()), functions)
        })
        .collect();
    assert_eq!(writers, expected);
}

#[test]
fn the_check_sees_writes_and_ignores_reads() {
    let t = TABLES[1];
    assert_eq!(
        writes(&format!(
            "UPDATE {t} e SET error_code=$1,state='failed' WHERE e.state='queued'"
        )),
        [(t, "failed".to_owned())]
    );
    assert_eq!(
        writes(&format!("INSERT INTO {t}(a,state) VALUES($1,'queued')")),
        [(t, "queued".to_owned())]
    );
    for read in [
        format!("UPDATE {t} SET turn_id=$1 WHERE state='queued'"),
        format!("UPDATE {t} SET delivery_state='x' WHERE a=1"),
        format!("SELECT state FROM {t} WHERE state='queued'"),
    ] {
        assert!(writes(&read).is_empty(), "{read}");
    }
}

/// Whoever ends an attempt also says what comes of it: the message runs again
/// or its Intern hears of it (`retry.rs`, `ended_tx`), or, where nothing can
/// run again, only the second (`queue_intern_reports_tx`). Whoever ends a
/// message that waits says that (`never_begun_tx`). One that does not leaves
/// an Intern waiting for good for a thread that is over.
#[test]
fn whoever_ends_an_attempt_tells_its_intern() {
    const ENDS: [&str; 9] = [
        "remove_tx(",
        "dropped_tx(",
        "stopped_unsent_tx(",
        "lost_tx(",
        "unsendable_tx(",
        "cancel_tx(",
        "deleted_tx(",
        "delivered_tx(",
        "report_tx(",
    ];
    const TELLS: [&str; 3] = [
        ".ended_tx(",
        ".queue_intern_reports_tx(",
        "::never_begun_tx(",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    let (mut enders, mut silent) = (0, BTreeSet::new());
    for path in paths {
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        if file == LINT || file == "runtime/messages/transitions.rs" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        // Calls of the transitions, not of methods that end the same way.
        let ends = ENDS.iter().any(|end| {
            text.contains(&format!("transitions::{end}"))
                || text.contains(&format!(" {end}")) && text.contains("transitions::{")
        });
        if ends {
            enders += 1;
            if !TELLS.iter().any(|tell| text.contains(tell)) {
                silent.insert(file);
            }
        }
    }
    assert!(enders > 6, "found only {enders} files that end attempts");
    assert!(
        silent.is_empty(),
        "these end attempts and tell nobody: {silent:#?}"
    );
}

/// I6: a computer is started for a message by the wake rule
/// (`messages/wake.rs`) and by nothing else. Every other file that names the
/// lifecycle's wake is listed here with its reason.
#[test]
fn only_the_wake_rule_starts_a_computer_for_a_message() {
    const RULE: &str = "runtime/messages/wake.rs";
    let allowed: [(&str, &[&str]); 2] = [
        (
            "task_command_wake_tx(",
            // Where it is defined. The rule's file also wakes for an answer,
            // which resumes a turn and is not a message.
            &[RULE, "runtime/lifecycle/task_wake.rs"],
        ),
        (
            "start_task_wake_tx(",
            // Where it is defined, and the computer's own controller, which
            // reads no message.
            &[
                RULE,
                "runtime/lifecycle/task_wake.rs",
                "runtime/controller.rs",
            ],
        ),
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    let mut elsewhere = BTreeSet::new();
    let mut rule = String::new();
    for path in paths {
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        if file == LINT {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for (call, files) in allowed {
            if text.contains(call) && !files.contains(&file.as_str()) {
                elsewhere.insert(format!("{file} calls {call}..)"));
            }
        }
        if file == RULE {
            rule = text;
        }
    }
    assert!(
        elsewhere.is_empty(),
        "only runtime/messages/wake.rs starts a computer for a message: {elsewhere:#?}"
    );
    assert!(rule.contains("task_command_wake_tx("), "the rule wakes");
}

/// How often a message has asked for its computer, and why it waits, are
/// written by [`super::transitions`] only.
#[test]
fn only_transitions_write_a_messages_wakes_and_why_it_waits() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    let mut elsewhere = BTreeSet::new();
    for path in paths {
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        if file == "runtime/messages/transitions.rs" || file == LINT {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for column in ["wake_attempts=", "wake_next_at=", "held_reason="] {
            if text.contains(column) {
                elsewhere.insert(format!("{file} writes {column}"));
            }
        }
    }
    assert!(elsewhere.is_empty(), "{elsewhere:#?}");
}
