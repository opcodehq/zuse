# Sensitive text

**Hide sensitive text** covers credentials, email and IP addresses, amounts of
money and pairing codes while someone shares or records their screen. It changes
what the desktop app paints, never the data: copying, sending and saving use the
real text. The web client and the phone apps don't have it yet.

| Part | Where |
| --- | --- |
| Finds sensitive text | `crates/sensitive`, which has no dependencies |
| The on/off value and the blocks | `crates/viewport/src/privacy.rs` |
| The saved choice, the closed eye and the window cover | `crates/ui/src/sensitive_text.rs` |

## Show new text

Wrap text that comes from a chat, an agent, a person, an account, a file, a
command, a network, a bill or an error:

```rust
div().child(SensitiveText::new(error))     // Covers what it finds.
div().child(SensitiveText::value(address)) // Covers all of it.
```

No check catches a forgotten label. Its text stays readable while sensitive text
is hidden. Translations and other fixed words, counts, times, and the names of
projects, branches and computers need nothing.

- A text input that shows what is typed into it calls `with_sensitive_text()`.
- Text for a system notification or a native menu goes through
  `privacy::with_dots`.
- A view that paints its own lines asks `privacy::hidden_in` what to hide, makes
  that part of the text invisible with `privacy::clear` and paints
  `privacy::cover` over it.
- A new kind of window shows `sensitive_text::eye`, so people can turn hiding off
  there too.
- The older shared view (`WorkspaceView`) hides nothing by itself. The desktop
  window that hosts it goes through `sensitive_text::cover_window`, which covers
  all of it.

The real text is still laid out under the blocks, so nothing moves when they
appear.

## Find secrets elsewhere

Any crate can ask the detector:

```rust
use zuse_sensitive::{Kind, find};

for part in find(pasted) {
    if part.kind == Kind::Credential {
        let secret = &pasted[part.range];
    }
}
```

- Ranges are in order, never overlap and start and end between characters.
- In `API_KEY=value` the range is the value alone.
- A private key is one range per line, without its `BEGIN` and `END` lines,
  because views draw line by line. Join the neighbours to get the whole key.
  `Lines` reads a text piece by piece and remembers that it is inside a key.
- The detector would rather miss something than cover ordinary text.
  `tests/ordinary.rs` lists what it must leave alone. Code that removes secrets
  from logs or stored text wants the opposite and keeps its own filters.

## Add a format

Add the prefix to `FORMATS` in `token.rs` and an example to
`tests/sensitive.rs`. There, `«` and `»` mark what must be found, and `#` stands
for a long made-up key, so the repository holds nothing that a secret scanner
would report. Add names and code that look similar to `tests/ordinary.rs`.

A secret without a prefix is found by the name in front of it, as in
`DB_PASSWORD=value` or `API key: value`. Those names are in `Name::of` in
`assignment.rs`.
