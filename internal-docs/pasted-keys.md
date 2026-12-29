# Pasted keys

A key pasted into the message box becomes a chip. The agent can use the key and
the chat never holds it.

| Part | Where |
| --- | --- |
| Finds and names the keys in a paste | `split` in `crates/sensitive` |
| The same for the web client | `crates/web-sensitive`, built by `apps/web-solid/scripts/build-wasm.mjs` |
| The chip as text, and what the agent reads | `crates/protocol/src/pasted_keys.rs` |
| The files | `crates/engine/src/pasted_keys.rs` |
| Desktop chips | `crates/ui/src/composer/pasted_keys.rs` |
| Web chips | `pastedKeys.ts` and `PastedKeys.tsx` in the web composer |

## Where the value is

1. The paste puts `[NAME](zuse-secret:<id>)` in the text. The client keeps the
   value in memory under that id. Drafts, undo steps and other devices get the
   chip alone, so the value is gone after a restart and the chip says so. In the
   web client's plain text box the chip is a token such as `[NAME]`.
2. Sending first calls `StorePastedKey` on the computer that runs the chat. It
   writes the value to a file of its own in `pasted-keys` in the data folder,
   readable by the owner only, and returns the path.
3. The message is sent with `[NAME](zuse-secret:<path>)`. `harness_prompt` turns
   that into the name and the path for the agent. Only a path the store writes
   counts, a file with 32 hex characters in a `pasted-keys` folder. A chip can come
   from outside and shows only its name, so any other path stays visible text.
4. The file is deleted after 24 hours. Until then, what an agent prints of the
   value shows as `[redacted]`.

Paste as text puts back exactly what was pasted, and Cmd+Shift+V or Ctrl+Shift+V
pastes without looking for keys. An answer to an agent's question keeps its text:
the answer goes to the agent as it is.

A computer without the `pasted-keys-v1` capability would show the agent a link it
can't read, and a new cloud chat has no computer yet. In both cases the client
doesn't send, says why and keeps the draft.

## What this doesn't promise

The agent runs as the same user and can read the file, which is the point. So can
any other program of that user. Use `request_secret` when the agent should not
see the value: see [private secret requests](design/private-secret-requests.md).
