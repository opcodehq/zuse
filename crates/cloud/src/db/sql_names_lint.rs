//! Source check: every table the server's SQL names exists in a migration,
//! and no SQL names a column after the Intern rename.
//!
//! Migrations are never edited, so tables and columns keep the names they
//! were created with (`zuse_rust_slack_zappers`, `zapper_id`, ...) even where
//! the code now says Intern. A rename that reaches SQL text fails at runtime
//! with `cloud_database_unavailable`; this check fails at test time instead.
//! It reads every string literal in `crates/cloud/src`, including those
//! inside macros and multi-line SQL.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    str::FromStr,
};

/// Names in literals that are not a migration's table, each checked for
/// existence (or matched as a prefix) where it is used.
const ALLOWED: &[&str] = &[
    // Billing cutover probes `information_schema` before touching it.
    "zuse_rust_project_cache_preparations",
    // A test's table-name prefix.
    "zuse_rust_account_event",
];

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, ext, out);
        } else if path.extension().is_some_and(|e| e == ext) {
            out.push(path);
        }
    }
}

fn literals(tokens: proc_macro2::TokenStream, out: &mut Vec<String>) {
    for token in tokens {
        match token {
            proc_macro2::TokenTree::Group(group) => literals(group.stream(), out),
            proc_macro2::TokenTree::Literal(literal) => {
                let token = proc_macro2::TokenTree::Literal(literal).into();
                if let Ok(text) = syn::parse2::<syn::LitStr>(token) {
                    out.push(text.value());
                }
            }
            _ => {}
        }
    }
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

fn looks_like_sql(text: &str) -> bool {
    words(text).any(|w| {
        matches!(
            w,
            "SELECT" | "INSERT" | "UPDATE" | "DELETE" | "WHERE" | "CREATE" | "ALTER" | "JOIN"
        )
    })
}

#[test]
fn sql_names_only_tables_and_columns_the_migrations_create() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sql = Vec::new();
    files(&root.join("migrations"), "sql", &mut sql);
    files(&root.join("src"), "sql", &mut sql);
    assert!(sql.len() > 100, "found only {} SQL files", sql.len());
    let schema: BTreeSet<String> = sql
        .iter()
        .flat_map(|path| {
            let text = std::fs::read_to_string(path).unwrap();
            words(&text).map(str::to_owned).collect::<Vec<_>>()
        })
        .collect();
    let mut sources = Vec::new();
    files(&root.join("src"), "rs", &mut sources);
    let mut missing = BTreeSet::new();
    let mut renamed = BTreeSet::new();
    for path in sources {
        let text = std::fs::read_to_string(&path).unwrap();
        let tokens = proc_macro2::TokenStream::from_str(&text)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut found = Vec::new();
        literals(tokens, &mut found);
        let relative = path.strip_prefix(root).unwrap().display().to_string();
        for literal in found {
            for word in words(&literal) {
                // `zuse_rust_{table}` patterns end at the placeholder.
                if word.starts_with("zuse_rust_")
                    && !word.ends_with('_')
                    && !schema.contains(word)
                    && !ALLOWED.contains(&word)
                {
                    missing.insert(format!("{relative}: {word}"));
                }
            }
            if looks_like_sql(&literal) {
                // Quoted SQL strings are stored values and JSON keys, which
                // readers accept under either name; identifiers are not.
                let identifiers: String =
                    literal.split('\'').step_by(2).collect::<Vec<_>>().join(" ");
                for word in words(&identifiers) {
                    let lower = word.to_ascii_lowercase();
                    if lower.contains("intern") && !lower.contains("internal") {
                        renamed.insert(format!("{relative}: {word}"));
                    }
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "tables no migration creates: {missing:#?}"
    );
    assert!(
        renamed.is_empty(),
        "SQL names no migration creates (tables and columns keep their zapper names): {renamed:#?}"
    );
}

/// The deploy's migration runner (`infra/cloud/database.py`) runs every file
/// in one transaction and refuses a file that could not: one with a psql
/// command, or with the word below anywhere, a comment included. This fails
/// here instead of when a server is deployed.
#[test]
fn every_migration_is_one_the_deploy_runner_takes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut all = Vec::new();
    files(&root, "sql", &mut all);
    let word = ["CONCUR", "RENTLY"].concat();
    let refused: Vec<_> = all
        .iter()
        .filter(|path| {
            let sql = std::fs::read_to_string(path).unwrap();
            sql.lines().any(|line| line.trim_start().starts_with('\\'))
                || sql
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|w| w == word)
        })
        .collect();
    assert!(refused.is_empty(), "the deploy runner refuses {refused:#?}");
}
