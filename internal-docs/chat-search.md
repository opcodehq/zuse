# Message search

The palette finds chats by what was said in them. Each engine keeps a full-text
index of the messages on its computer; both clients ask with one request and
draw what comes back.

- Engine: `crates/engine/src/chat_search.rs` (service and ranking),
  `chat_search/index.rs` (the file), `chat_search/text.rs` (words, queries,
  snippets).
- Request: `SearchMessages`, types in `crates/protocol/src/message_search.rs`.
- Clients: `Palette.tsx` and `Find.tsx` in the web app,
  `shell/command_palette.rs` and `transcript/find.rs` on the desktop.

## What is indexed

The user's messages and the agent's prose, in every chat of this device that
the lists show, archived ones included.

Left out on purpose:

- **Tool calls and their output, reasoning, errors and cards.** Tool output is
  machine text, many times larger than the conversation, so it would bury what
  people said and make the file many times bigger. It is also collapsed in the
  transcript, so a hit would have nowhere visible to land. Files are found with
  the palette's Files and In Files groups.
- **Side chats, worker chats and Intern conversations.** The palette's Threads
  group does not list them either.
- **Text after the first 64 KiB of one message part.** That is a pasted log.

**Code blocks inside a message are indexed**, because people remember a command
or a function name from a reply. They count for less than prose: a message that
talks about `retry` ranks above one whose code happens to contain it.

## Words and queries

A word is a run of letters and digits, without case or accents. Everything else
separates, so `src/chat_store.rs` is the four words `src chat store rs` in a
row, and any part of the path finds it. Words inside a camel-case name
(`verifySignature`) are indexed too, at a lower weight. Characters of scripts
written without spaces are a word each.

- Several words must all be in the same text part of a message. What a person wrote
  is one part. An agent's reply has one before and one after each tool call, and
  words from two of them do not match together: the row shows one part and opens there.
- The last word matches as a prefix, because it is still being typed.
- One of a letter or two after other words does not have to be there. It would
  match nearly everything and read much of the index. Messages with it as a whole
  word come first (`ready 3`). Written together with another word (`retry.rs`) it
  must be there, unless no message has it (`retry.r`).
- `"quoted words"` must be next to each other, and so must the parts of a path.
- Fewer than three letters search nothing (two are enough in Chinese, Japanese
  and Korean). The engine applies `long_enough`; the clients check it too, only
  to save a request.

A word in more than 10,000 messages is ranked in the 5,000 at either end of the
index. Those are the newest: the first run starts with the most recent chats, and
later messages are added at the end.

The best 400 text matches, at most twelve from one chat, are then reordered: the
user's own messages count 1.2 times, age takes away up to half, an archived chat
counts half. A chat is listed once, with its best match. Its other matches are the
next ones in find in chat, which opens with the result.

The engine also cuts the snippet: the message as its reader sees it, without list,
quote and table marks, a link as its label. An address is shown only when nothing
else matches. A snippet never runs from prose into a code block or back. The engine
marks the matches in it as byte ranges, and names the text to `find` in the opened
chat: the match, or the link's label when only its address matched. Clients do none
of that.

## The file

`chat-search.sqlite3`, beside `docs.sqlite3` in the profile. It holds nothing
that cannot be read again, so it is never migrated or repaired: another
`VERSION` or a corruption error deletes the file and starts over. Any other error,
such as a full disk, keeps it. Raise `VERSION` when the tables, the word splitting or
what is indexed changes.

`docs.sqlite3` counts the saves of each chat in `snapshot_versions`, with
triggers, so no writer can forget. The index stores the count it read. Comparing
the two is the whole recovery story: the first run, a crash, a missed message
and a rebuilt file all look like chats that are behind.

Deleting a chat removes its rows and overwrites them (`secure_delete`). The word
table only marks words as deleted, so once nothing else is waiting it is rewritten
a few pages at a time until they are gone, and the write-ahead log is emptied. The
`erasing` table remembers this across a restart. Other edits do not start it: words
of a message that was rewritten stay in the file until then.

## Staying out of the way

One background thread does all the writing.

- It starts three seconds after the engine, and reads chats that are behind most
  recent first, resting three times as long as each one took.
- A running chat is read at most every two seconds, and no sooner than twenty
  times what the last read cost.
- Only passages whose text changed are written.
- One chat is in memory at a time. The two connections cache 4 MiB each.
- After a failed write nothing is read for a minute, then two, up to sixteen.
- A chat whose saved messages could not be read is read again after a minute.
- One search runs at a time. The others wait outside the blocking threads the
  engine shares, and a search whose caller is gone stops.

While it catches up, answers say `indexing`. The palette shows what is there
already and asks again. A file that cannot be opened or written does not count
as catching up, so the palette stops asking.

## Speed

`cargo test -p zuse-engine --lib chat_search::tests::measure -- --ignored --nocapture`
seeds 200 chats with 6,000 messages and prints the times. `CHATS=3400` makes it
102,000 messages.

Median of 40 runs each, an unoptimized test build on a shared Linux VM. 6,000
messages are 5.8 MB of text and an 8.4 MB file, indexed in 1.7 s without the rests.

| Query | 6,000 messages | 102,000 messages |
| --- | --- | --- |
| `ses` | 18 ms | 37 ms |
| `the` (in nearly every message) | 19 ms | 43 ms |
| `session token` | 27 ms | 121 ms |
| `session t` | 19 ms | 42 ms |
| `the a` | 19 ms | 42 ms |
| `"session token"` | 7 ms | 77 ms |
| `session token ret` | 25 ms | 88 ms |
| `src/module_12/file` | 7 ms | 39 ms |
| no match | 0.2 ms | 2 ms |

The palette waits 80 ms after the last keystroke before it asks. Enter pressed
before the messages are there opens the first row once they are, unless more is
typed or another tab or row is chosen first.

## Other computers

The desktop asks this computer's engine and that of every connected computer in
the sidebar, each over its own connection (`Shell::search_palette_messages`).
Scores of two indexes do not compare, so the lists take turns: the best of each
computer, the newest first, then the second of each. The palette waits 600 ms
for the others. One that is offline, slower, or from before message search is
left out without a message. When this computer's own search fails, the others'
messages are listed and the group says that it failed.

The web app talks to one engine and searches that one. `SearchMessages` takes a
`targetDeviceId` like other device requests, but no running engine has the
links to forward it (`EngineCore::set_links` is only called in tests).

## The list while typing

Messages come 80 ms or more after the names of threads, commands and files, so
they are listed below those. So that nothing moves twice:

- In Files, the one section below them, keeps its rows until the messages are
  there, and both change at once;
- the palette keeps its top edge and only grows downward;
- Files and Messages show no "Searching…" there;
- "No results" waits for the messages and for a pause in typing. Its place stays
  empty until then, except after a query that no message matched: adding letters
  to it cannot find one.

## Opening a result

Choosing a row opens the chat, opens find in chat on the matched text, and moves
to that message. Work folded under a finished turn and long prompts are opened
if they hide the match. If the message is older than the loaded history, the
desktop loads back to it first.

## Not covered

- **Chats on cloud computers.** They hold no index, and one that sleeps would
  have to be woken to search. Covering them needs an index on the cloud side.
- The hosted web app has no computer of its own, so it does not ask.
