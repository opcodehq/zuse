# Zuse's copy of signal-hook-registry

This is signal-hook-registry 1.4.8 from crates.io with one change: `Slot::new`
in `src/lib.rs` installs handlers with `SA_ONSTACK`.

The app links Go (`packages/tailnet-go`), and Go requires every handler in the
process to use the alternate signal stack. Without the flag, a handler that
lands on a Go thread runs on a goroutine's small stack and overwrites the memory
next to it. Go's garbage collector later aborts the app with errors such as
"unexpected return pc" or "found pointer to free object".

Tokio, async-signal and fff-search all register through this crate, so the flag
belongs here rather than at each caller. The root `Cargo.toml` selects this copy
with `[patch.crates-io]`, and `crates/tailnet/tests/signal_stack.rs` checks it.

Cargo ignores the patch if `Cargo.lock` moves to a version other than the one
here. Delete this directory and the patch once upstream sets the flag.
