//! Source check: every message enters through [`super::accept`]. Whatever
//! seals a command for a computer, or writes a message's first row, is used
//! only by the functions listed here: the ones `accept_tx` reaches, and the
//! controls that carry no message. A new caller fails until it is listed,
//! which is the moment to ask why it is not a call to `accept_message`.
//!
//! The one exception is [`EXCEPTION`]: a turn a computer started itself.
use super::writers_lint::{sources, test_only};
use quote::ToTokens;
use std::{collections::BTreeSet, path::Path};
use syn::visit::Visit;

/// The one SQL statement that hands a computer a command.
const INSERT: &str = "INSERT INTO zuse_rust_mailbox_commands";

/// The single message that does not enter through `accept_tx`: a turn its
/// computer started itself for an automation of its project. Nothing seals
/// it, nothing is sent to a computer for it, and the server neither runs it
/// again nor wakes for it; it is recorded when the computer tells of it, by
/// this one writer from this one function.
const EXCEPTION: (&str, (&str, &str)) = (
    "self_started_tx",
    ("runtime/messages/self_started.rs", "self_started_turn"),
);

/// What is guarded, and who may use it: `(file, function)`.
const ALLOWED: &[(&str, &[(&str, &str)])] = &[
    (
        INSERT,
        &[
            // Every command of a computer the server accepts messages for.
            (
                "runtime/task_commands/admission.rs",
                "insert_task_envelope_tx",
            ),
            // Commands an app sealed itself, for computers from before the
            // server accepted messages. Refused for every other computer.
            ("runtime/mailbox.rs", "command_enqueue"),
        ],
    ),
    (
        "command_enqueue",
        &[("routes.rs", "router"), ("routes.rs", "command_enqueue")],
    ),
    (
        "insert_task_envelope_tx",
        &[
            (
                "runtime/task_commands/admission.rs",
                "task_seal_submit_inner_tx",
            ),
            // An Intern call: a command on its own lane, never chat text.
            ("runtime/intern_calls.rs", "intern_call_submit"),
        ],
    ),
    (
        "task_seal_submit_inner_tx",
        &[
            ("runtime/task_commands/admission.rs", "task_seal_submit_tx"),
            (
                "runtime/task_commands/admission.rs",
                "task_seal_interrupt_dependency_tx",
            ),
            ("runtime/task_commands/admission.rs", "task_seal_queued_tx"),
        ],
    ),
    // Controls: Stop, answers and chat commands. `control_tx` is reached only
    // by a request that is not a message.
    (
        "task_seal_submit_tx",
        &[("runtime/task_commands/admission.rs", "control_tx")],
    ),
    // The Stop a message joining a running turn waits for.
    (
        "task_seal_interrupt_dependency_tx",
        &[("runtime/task_commands/queue.rs", "task_queue_action_tx")],
    ),
    // A message sealed for its computer: at once, by the drain, or by Send
    // now. All three are reached from `accept.rs`.
    (
        "task_seal_queued_tx",
        &[
            ("runtime/messages/accept.rs", "send_at_once_tx"),
            ("runtime/messages/promote.rs", "promote_tx"),
            ("runtime/task_commands/queue.rs", "task_queue_action_tx"),
        ],
    ),
    (
        "task_queue_action_tx",
        &[
            ("runtime/messages/accept.rs", "accept_labelled_tx"),
            ("runtime/messages/accept.rs", "send_waiting_now_tx"),
            // Edits, moves and removals of a message that waits.
            ("runtime/task_commands/admission.rs", "control_tx"),
        ],
    ),
    // A message's first row.
    (
        "waiting_tx",
        &[("runtime/task_commands/queue.rs", "append")],
    ),
    (
        "sent_at_once_tx",
        &[("runtime/messages/accept.rs", "send_at_once_tx")],
    ),
    (EXCEPTION.0, &[EXCEPTION.1]),
    // The way in itself: a request, or a new computer's first message.
    (
        "accept_labelled_tx",
        &[
            ("runtime/messages/accept.rs", "accept_tx"),
            ("runtime/task_commands/initial.rs", "accept_launch_tx"),
        ],
    ),
    (
        "accept_tx",
        &[(
            "runtime/task_commands/admission.rs",
            "task_command_submit_tx",
        )],
    ),
    // A conversation moving to another computer takes its waiting messages.
    ("carry_tx", &[("runtime/handoff.rs", "handoff_create")]),
    ("carried_back_tx", &[("runtime/handoff.rs", "fail_tx")]),
];

/// Each use of something guarded in `source`: `(function, what)`. A function
/// is named by the item that holds it, so a closure or a static's
/// initializer counts as its item.
fn uses(source: &str) -> BTreeSet<(String, &'static str)> {
    let mut seen = Uses::default();
    seen.visit_file(&syn::parse_file(source).expect("source parses"));
    seen.found
}

#[derive(Default)]
struct Uses {
    found: BTreeSet<(String, &'static str)>,
}
impl Uses {
    fn body(&mut self, function: &syn::Ident, tokens: proc_macro2::TokenStream) {
        for token in tokens {
            match token {
                proc_macro2::TokenTree::Group(group) => self.body(function, group.stream()),
                proc_macro2::TokenTree::Ident(name) => {
                    let name = name.to_string();
                    for (guarded, _) in ALLOWED {
                        if *guarded == name {
                            self.found.insert((function.to_string(), guarded));
                        }
                    }
                }
                token @ proc_macro2::TokenTree::Literal(_) => {
                    if let Ok(text) = syn::parse2::<syn::LitStr>(token.into())
                        && text.value().contains(INSERT)
                    {
                        self.found.insert((function.to_string(), INSERT));
                    }
                }
                proc_macro2::TokenTree::Punct(_) => {}
            }
        }
    }
}
impl<'a> Visit<'a> for Uses {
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
    fn visit_item_fn(&mut self, item: &'a syn::ItemFn) {
        if !test_only(&item.attrs) {
            self.body(&item.sig.ident, item.block.to_token_stream());
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'a syn::ImplItemFn) {
        if !test_only(&item.attrs) {
            self.body(&item.sig.ident, item.block.to_token_stream());
        }
    }
    fn visit_item_const(&mut self, item: &'a syn::ItemConst) {
        self.body(&item.ident, item.expr.to_token_stream());
    }
    fn visit_item_static(&mut self, item: &'a syn::ItemStatic) {
        self.body(&item.ident, item.expr.to_token_stream());
    }
}

#[test]
fn every_message_enters_through_accept() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = Vec::new();
    sources(&root, &mut paths);
    assert!(paths.len() > 100, "found only {} sources", paths.len());
    let mut found = BTreeSet::new();
    for path in paths {
        let file = path.strip_prefix(&root).unwrap().display().to_string();
        if file == "runtime/messages/accept_lint.rs" {
            continue;
        }
        for (function, what) in uses(&std::fs::read_to_string(&path).unwrap()) {
            found.insert((what, file.clone(), function));
        }
    }
    let allowed: BTreeSet<(&str, String, String)> = ALLOWED
        .iter()
        .flat_map(|(what, users)| {
            users
                .iter()
                .map(move |(file, function)| (*what, file.to_string(), function.to_string()))
        })
        .collect();
    let bypasses: Vec<_> = found.difference(&allowed).collect();
    assert!(
        bypasses.is_empty(),
        "a message enters only through runtime/messages/accept.rs; not listed: {bypasses:#?}"
    );
    let gone: Vec<_> = allowed.difference(&found).collect();
    assert!(gone.is_empty(), "listed but no longer there: {gone:#?}");
}

/// The exception is one writer with one caller, and that caller reaches
/// nothing that sends a computer a command.
#[test]
fn the_one_exception_seals_nothing() {
    let (writer, (file, function)) = EXCEPTION;
    let users: Vec<_> = ALLOWED
        .iter()
        .filter(|(what, _)| *what == writer)
        .flat_map(|(_, users)| users.iter())
        .collect();
    assert_eq!(users, [&(file, function)]);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let source = std::fs::read_to_string(root.join(file)).unwrap();
    let used: Vec<_> = uses(&source)
        .into_iter()
        .filter(|(by, _)| by == function)
        .map(|(_, what)| what)
        .collect();
    assert_eq!(used, [writer]);
}

#[test]
fn the_check_sees_a_planted_bypass() {
    // A function that seals a run by itself, a batch that writes the
    // computer's command in its own SQL, and an older enqueue.
    let planted = r##"
        impl RuntimeControl {
            async fn shortcut(&self) {
                self.insert_task_envelope_tx(tx, row, &envelope, "task-execution:s", now).await?;
            }
            async fn older(&self) {
                tokio::join!(self.command_enqueue(id, access, envelope, now));
            }
            fn reads(&self) {
                sqlx::query("SELECT 1 FROM zuse_rust_mailbox_commands WHERE command_id=$1");
            }
        }
        static BATCH: LazyLock<String> = LazyLock::new(|| {
            format!("{}", r#"INSERT INTO zuse_rust_mailbox_commands(workspace_id) SELECT 1"#)
        });
        #[cfg(test)]
        mod tests {
            fn fixture() {
                insert_task_envelope_tx();
            }
        }
    "##;
    let found: Vec<(String, &str)> = uses(planted).into_iter().collect();
    assert_eq!(
        found,
        [
            ("BATCH".to_owned(), INSERT),
            ("older".to_owned(), "command_enqueue"),
            ("shortcut".to_owned(), "insert_task_envelope_tx"),
        ]
    );
}
