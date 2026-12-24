//! Source check: no transaction or pool connection is held across an await
//! on something else (DB-6, ZUSE-78).
//!
//! For every function in `crates/cloud/src` it finds the bindings that hold
//! a connection (`let tx = pool.begin().await`, `pool.begin_with(..)`,
//! `owned_transaction(..)`, `pool.acquire()`, `locked(..)`) and follows them
//! to their `commit`, `rollback` or `drop`. Every `.await` in between must use the held
//! connection (or a transaction begun on it): an await on anything else is
//! a network call, another pool acquire or a sleep made while the
//! connection sits idle, which is what stalled the 3-connection shared pool
//! for 30 s at a time.
//!
//! It is a lexical check: helpers that receive the transaction are trusted,
//! and an await inside a branch after that branch committed is not flagged.
//! Sites that predate the check and are not fixed yet are listed in
//! [`KNOWN`]; fixing one means deleting its line, and a new one fails the
//! test with its function and the awaited expression.
use quote::ToTokens;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use syn::visit::{self, Visit};

/// `path::function` of scopes still awaiting other work while a connection
/// is held. Each is a known DB-6 gap; see
/// `internal-docs/reliability/database-connections.md`.
const KNOWN: &[&str] = &[
    // Embedded billing engine calls inside the owner's billing transaction.
    "billing/native/agreements.rs::assign_workspace_agreement",
    "billing/native/commerce.rs::enroll_native",
    "billing/native/commerce.rs::native_payment",
    "billing/native/commerce.rs::native_portal",
    "billing/native/mod.rs::maintain_native_account",
    "billing/native/mod.rs::native_operation",
    "billing/native/models.rs::drive_model_request",
    "billing/native/projection.rs::native_webhook",
    "billing/native/projection.rs::sync_native_subscriptions",
    // Discord and Slack API calls inside a request's transaction.
    "discord/oauth.rs::confirm",
    "discord/shared.rs::add_to_server",
    "slack/http.rs::callback",
    "slack/http.rs::confirm",
    // Object storage calls inside a transaction.
    "drive/uploads.rs::sweep_uploads",
    "runtime/assets.rs::sweep_launch_assets_once",
    "runtime/drive_cleanup.rs::purge_personal_drive",
    "runtime/tool_output.rs::tool_output_upload",
    "runtime/transcript.rs::transcript_upload",
    // Workspace directory (WorkOS) calls under the organization lock, which
    // holds a shared connection (`transition::locked`) or transaction.
    "personal_migration.rs::migrate",
    "routes/chat_sharing.rs::update",
    "routes/workspace_administration.rs::rename",
    "routes/workspace_administration.rs::request_deletion",
    "routes/workspace_members.rs::create_workspace",
    "routes/workspace_members.rs::invite",
    "routes/workspace_members/incoming.rs::respond",
    "routes/workspace_members/seats.rs::bootstrap_workspace_owner",
    "routes/workspace_members/seats.rs::reconcile_workspace_seats",
    "routes/workspace_members/transition.rs::accept_invitation",
    "routes/workspace_members/transition.rs::submit",
    // Operator plugin migration: runs statements on the pool while its
    // migration lock transaction is open (not run by `serve`).
    "plugins.rs::migrate",
];

/// Awaits on in-process primitives, which never wait on the network or a pool.
const IN_PROCESS: &[&str] = &["lock", "lock_owned", "read", "write", "notified", "recv"];

#[test]
fn no_transaction_scope_awaits_anything_else() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    modules(&root.join("lib.rs"), &root, &mut files);
    assert!(files.len() > 100, "found only {} modules", files.len());
    let mut found = BTreeSet::new();
    let mut details = Vec::new();
    for (file, parsed) in files {
        let relative = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let mut functions = Functions::default();
        functions.visit_file(&parsed);
        for (function, awaited) in functions.violations {
            let site = format!("{relative}::{function}");
            details.push(format!("{site}: awaits `{awaited}`"));
            found.insert(site);
        }
    }
    let known: BTreeSet<String> = KNOWN.iter().map(|s| (*s).to_owned()).collect();
    let new: Vec<_> = details
        .iter()
        .filter(|d| !known.iter().any(|k| d.starts_with(&format!("{k}:"))))
        .collect();
    assert!(
        new.is_empty(),
        "These functions hold a database transaction or pool connection while \
         awaiting something else (network, another pool, a sleep). Read in a \
         short transaction, commit, call out, then write in another short \
         transaction; or take a session lock (`crate::db::session_lock`) for \
         mutual exclusion. See internal-docs/reliability/database-connections.md.\n{}",
        new.iter()
            .map(|d| format!("  {d}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let fixed: Vec<_> = known.difference(&found).collect();
    assert!(
        fixed.is_empty(),
        "No longer found; delete from KNOWN in {}: {fixed:?}",
        file!()
    );
}

/// Every module of the library outside `#[cfg(test)]`, following `mod`
/// declarations from `lib.rs` (and their `#[path]`s).
fn modules(file: &Path, children: &Path, out: &mut Vec<(PathBuf, syn::File)>) {
    let source =
        std::fs::read_to_string(file).unwrap_or_else(|error| panic!("{}: {error}", file.display()));
    let parsed = syn::parse_file(&source)
        .unwrap_or_else(|error| panic!("{} does not parse: {error}", file.display()));
    declared(&parsed.items, file, children, out);
    out.push((file.to_owned(), parsed));
}

fn declared(
    items: &[syn::Item],
    file: &Path,
    children: &Path,
    out: &mut Vec<(PathBuf, syn::File)>,
) {
    for item in items {
        let syn::Item::Mod(module) = item else {
            continue;
        };
        if is_test(&module.attrs) {
            continue;
        }
        let name = module.ident.to_string();
        if let Some((_, items)) = &module.content {
            declared(items, file, &children.join(&name), out);
            continue;
        }
        let path = module.attrs.iter().find_map(|attr| match &attr.meta {
            syn::Meta::NameValue(value) if value.path.is_ident("path") => match &value.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(path),
                    ..
                }) => Some(file.parent().unwrap().join(path.value())),
                _ => None,
            },
            _ => None,
        });
        let path = path.unwrap_or_else(|| {
            let flat = children.join(format!("{name}.rs"));
            if flat.exists() {
                flat
            } else {
                children.join(&name).join("mod.rs")
            }
        });
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let grandchildren = if stem == "mod" {
            path.parent().unwrap().to_owned()
        } else {
            path.parent().unwrap().join(&stem)
        };
        modules(&path, &grandchildren, out);
    }
}

fn is_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let text = attr.to_token_stream().to_string().replace(' ', "");
        text.contains("cfg(test)") || text.ends_with("test]") || text.contains("::test")
    })
}

#[derive(Default)]
struct Functions {
    violations: Vec<(String, String)>,
}

impl<'a> Visit<'a> for Functions {
    fn visit_item_mod(&mut self, item: &'a syn::ItemMod) {
        if !is_test(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_fn(&mut self, item: &'a syn::ItemFn) {
        if !is_test(&item.attrs) {
            self.function(&item.sig.ident, &item.block);
        }
    }
    fn visit_impl_item_fn(&mut self, item: &'a syn::ImplItemFn) {
        if !is_test(&item.attrs) {
            self.function(&item.sig.ident, &item.block);
        }
    }
    fn visit_item_impl(&mut self, item: &'a syn::ItemImpl) {
        if !is_test(&item.attrs) {
            visit::visit_item_impl(self, item);
        }
    }
}

impl Functions {
    fn function(&mut self, name: &syn::Ident, body: &syn::Block) {
        let mut openers = Openers::default();
        openers.visit_block(body);
        for (block, index, held) in openers.scopes {
            let mut scope = Scope {
                held: vec![held],
                awaited: Vec::new(),
            };
            for stmt in &block.stmts[index + 1..] {
                if scope.ends(stmt) {
                    break;
                }
                scope.visit_stmt(stmt);
            }
            for awaited in scope.awaited {
                self.violations.push((name.to_string(), awaited));
            }
        }
    }
}

/// Every `let <name> = <opens a connection>` in a function, as the block
/// that holds it and its statement index.
#[derive(Default)]
struct Openers<'a> {
    scopes: Vec<(&'a syn::Block, usize, String)>,
}

impl<'a> Visit<'a> for Openers<'a> {
    fn visit_block(&mut self, block: &'a syn::Block) {
        for (index, stmt) in block.stmts.iter().enumerate() {
            if let syn::Stmt::Local(local) = stmt
                && let Some(init) = &local.init
                && opens_connection(&init.expr)
                && let Some(name) = binding(&local.pat)
            {
                self.scopes.push((block, index, name));
            }
        }
        visit::visit_block(self, block);
    }
    fn visit_item_fn(&mut self, _: &'a syn::ItemFn) {}
}

fn binding(pat: &syn::Pat) -> Option<String> {
    match pat {
        syn::Pat::Ident(ident) => Some(ident.ident.to_string()),
        syn::Pat::Type(typed) => binding(&typed.pat),
        _ => None,
    }
}

/// Whether `expr` evaluates to a new transaction or pool connection:
/// `pool.begin().await?`, `self.owned_transaction(o).await.map_err(..)?`,
/// `transition::locked(pool, org).await?`. Only the expression's own chain
/// counts, never a block nested in it.
fn opens_connection(expr: &syn::Expr) -> bool {
    match expr {
        syn::Expr::Try(inner) => opens_connection(&inner.expr),
        syn::Expr::Paren(inner) => opens_connection(&inner.expr),
        syn::Expr::MethodCall(call) => opens_connection(&call.receiver),
        syn::Expr::Await(awaited) => match &*awaited.base {
            syn::Expr::MethodCall(call) => {
                let method = call.method.to_string();
                let receiver = call.receiver.to_token_stream().to_string();
                (method == "begin" && call.args.is_empty())
                    || method == "begin_with"
                    || method == "owned_transaction"
                    || (method == "acquire"
                        && call.args.is_empty()
                        && (receiver.contains("pool") || receiver.contains("conn")))
            }
            syn::Expr::Call(call) => matches!(
                &*call.func,
                syn::Expr::Path(path) if path.path.segments.last().is_some_and(|last| last.ident == "begin" || last.ident == "locked")
            ),
            _ => false,
        },
        _ => false,
    }
}

fn mentions(tokens: proc_macro2::TokenStream, names: &[String]) -> bool {
    tokens.into_iter().any(|token| match token {
        proc_macro2::TokenTree::Ident(ident) => names.iter().any(|name| ident == name),
        proc_macro2::TokenTree::Group(group) => mentions(group.stream(), names),
        _ => false,
    })
}

/// The statements after an opener, up to its commit, rollback or drop.
struct Scope {
    /// The held binding and transactions begun on it.
    held: Vec<String>,
    awaited: Vec<String>,
}

impl Scope {
    /// `tx.commit()`, `tx.rollback()` or `drop(tx)` as a statement of its own.
    fn ends(&self, stmt: &syn::Stmt) -> bool {
        let expr = match stmt {
            syn::Stmt::Expr(expr, _) => expr,
            syn::Stmt::Local(local) => match &local.init {
                Some(init) => &*init.expr,
                None => return false,
            },
            _ => return false,
        };
        let mut expr = expr;
        loop {
            match expr {
                syn::Expr::Try(inner) => expr = &inner.expr,
                syn::Expr::Await(inner) => expr = &inner.base,
                syn::Expr::MethodCall(call)
                    if matches!(call.method.to_string().as_str(), "commit" | "rollback") =>
                {
                    return mentions(call.receiver.to_token_stream(), &self.held);
                }
                syn::Expr::MethodCall(call) => expr = &call.receiver,
                syn::Expr::Call(call) => {
                    return matches!(&*call.func, syn::Expr::Path(p) if p.path.is_ident("drop"))
                        && call
                            .args
                            .iter()
                            .any(|arg| mentions(arg.to_token_stream(), &self.held));
                }
                _ => return false,
            }
        }
    }
}

impl<'a> Visit<'a> for Scope {
    fn visit_block(&mut self, block: &'a syn::Block) {
        for stmt in &block.stmts {
            if self.ends(stmt) {
                break;
            }
            self.visit_stmt(stmt);
        }
    }
    fn visit_local(&mut self, local: &'a syn::Local) {
        // `let tx = conn.begin().await` keeps using the held connection.
        if let Some(init) = &local.init
            && opens_connection(&init.expr)
            && mentions(init.expr.to_token_stream(), &self.held)
            && let Some(name) = binding(&local.pat)
        {
            self.held.push(name);
        }
        visit::visit_local(self, local);
    }
    fn visit_expr_await(&mut self, node: &'a syn::ExprAwait) {
        match &*node.base {
            // An inline `async { .. }.await` runs its body here.
            syn::Expr::Async(inner) => self.visit_block(&inner.block),
            base => {
                let in_process = matches!(
                    base,
                    syn::Expr::MethodCall(call)
                        if IN_PROCESS.contains(&call.method.to_string().as_str())
                );
                if !in_process && !mentions(base.to_token_stream(), &self.held) {
                    let text = base.to_token_stream().to_string();
                    self.awaited.push(text.chars().take(120).collect());
                }
                visit::visit_expr(self, base);
            }
        }
    }
    fn visit_expr_closure(&mut self, _: &'a syn::ExprClosure) {}
    fn visit_expr_async(&mut self, _: &'a syn::ExprAsync) {}
    fn visit_item_fn(&mut self, _: &'a syn::ItemFn) {}
}
