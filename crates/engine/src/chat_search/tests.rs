use super::text::{Query, columns, snippet, words};
use super::*;
use zuse_doc::{MessagePart, MessageRole, MessageStatus, SessionDoc, SessionMessageEntry};

const DEVICE: &str = "here";
const FAST: Pace = Pace {
    start: Duration::ZERO,
    settle: Duration::ZERO,
    chat_rest: 0,
    catch_up_rest: 0,
    compare: Duration::ZERO,
    retry: Duration::from_millis(400),
};

struct Fixture {
    dir: tempfile::TempDir,
    store: Arc<DocsStore>,
    chats: watch::Sender<Vec<Chat>>,
    search: ChatSearch,
}

fn chat(id: &str) -> Chat {
    serde_json::from_value(serde_json::json!({
        "id": id, "deviceId": DEVICE, "title": id, "archived": false,
        "cwd": null, "branch": null, "checkoutId": null, "config": null,
        "lastMessagePreview": null, "lastMessageAt": null, "createdAt": "2026-01-01T00:00:00Z",
    }))
    .unwrap()
}

fn text_part(id: &str, text: &str) -> MessagePart {
    MessagePart::Text {
        id: id.into(),
        text: text.into(),
    }
}

fn message(id: &str, role: MessageRole, parts: Vec<MessagePart>) -> SessionMessageEntry {
    SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: chrono::Utc::now().timestamp_millis(),
        device_id: DEVICE.into(),
        status: Some(MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn user(id: &str, text: &str) -> SessionMessageEntry {
    message(id, MessageRole::User, vec![text_part("t", text)])
}

fn agent(id: &str, text: &str) -> SessionMessageEntry {
    message(id, MessageRole::Assistant, vec![text_part("t", text)])
}

fn save(store: &DocsStore, id: &str, messages: &[SessionMessageEntry]) {
    let doc = SessionDoc::init(id).unwrap();
    for message in messages {
        doc.push_message(message).unwrap();
    }
    store
        .save_snapshot(id, &doc.export_snapshot().unwrap())
        .unwrap();
}

fn start(store: &Arc<DocsStore>, root: &Path, chats: &watch::Sender<Vec<Chat>>) -> ChatSearch {
    ChatSearch::start_at(store, root, chats.subscribe(), DEVICE, FAST)
}

/// An engine's worth of chats: `(id, messages)`, saved before the index starts.
fn fixture(saved: &[(&str, Vec<SessionMessageEntry>)]) -> Fixture {
    fixture_at(FAST, saved)
}

fn fixture_at(pace: Pace, saved: &[(&str, Vec<SessionMessageEntry>)]) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    for (id, messages) in saved {
        save(&store, id, messages);
    }
    let (chats, _) = watch::channel(saved.iter().map(|(id, _)| chat(id)).collect());
    let search = ChatSearch::start_at(&store, dir.path(), chats.subscribe(), DEVICE, pace);
    Fixture {
        dir,
        store,
        chats,
        search,
    }
}

/// Each message in a chat of its own, named after it.
fn one_each(messages: Vec<SessionMessageEntry>) -> Fixture {
    let ids: Vec<_> = messages.iter().map(|m| m.id.clone()).collect();
    let saved: Vec<_> = ids
        .iter()
        .map(String::as_str)
        .zip(messages.into_iter().map(|m| vec![m]))
        .collect();
    fixture(&saved)
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Fixture {
    fn result(&self, query: &str) -> SearchMessagesResult {
        let request = SearchMessagesRequest {
            query: query.into(),
            limit: None,
        };
        self.search.search(&request, |_| true, &Arc::default())
    }

    fn hits(&self, query: &str) -> Vec<MessageHit> {
        until("the index", || !self.result(query).indexing);
        self.result(query).hits
    }

    fn messages(&self, query: &str) -> Vec<String> {
        self.hits(query).into_iter().map(|h| h.message_id).collect()
    }

    /// A second engine start over the same files.
    fn restart(self) -> Self {
        let Fixture {
            dir,
            store,
            chats,
            search,
        } = self;
        search.shutdown();
        drop((search, store));
        let store = Arc::new(DocsStore::open(dir.path()).unwrap());
        let search = start(&store, dir.path(), &chats);
        Fixture {
            dir,
            store,
            chats,
            search,
        }
    }

    fn chats_read(&self) -> usize {
        let read = &self.search.inner.shared.chats_read;
        read.load(Ordering::Relaxed)
    }

    /// The index, as another program sees it.
    fn file(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(index::path(self.dir.path())).unwrap()
    }

    fn indexed_version(&self, chat: &str) -> Option<i64> {
        self.file()
            .query_row(
                "SELECT version FROM chats WHERE chat_id = ?1",
                [chat],
                |r| r.get(0),
            )
            .ok()
    }

    /// The word is in none of the index's files once erasing is done.
    fn assert_erased(&self, word: &str) {
        until("the words to be erased", || {
            self.file()
                .query_row("SELECT count(*) = 0 FROM erasing", [], |r| r.get(0))
                .unwrap()
        });
        for suffix in ["", "-wal"] {
            let mut file = index::path(self.dir.path()).into_os_string();
            file.push(suffix);
            let bytes = std::fs::read(file).unwrap();
            let word = word.as_bytes();
            assert!(!bytes.windows(word.len()).any(|at| at == word), "{suffix}");
        }
    }
}

/// What the row shows for a query, with its marked pieces.
fn line(text: &str, query: &str) -> (String, Vec<String>) {
    let found = snippet(text, &Query::parse(query).unwrap());
    let marked = marked(&found.text, &found.ranges);
    (found.text, marked)
}

/// The marked pieces of a snippet.
fn marked(text: &str, ranges: &[(u32, u32)]) -> Vec<String> {
    ranges
        .iter()
        .map(|(start, end)| text[*start as usize..*end as usize].to_owned())
        .collect()
}

#[test]
fn finds_what_both_sides_said_and_nothing_the_tools_printed() {
    let reply = message(
        "reply",
        MessageRole::Assistant,
        vec![
            MessagePart::Reasoning {
                id: "r".into(),
                text: "Maybe the walrus did it".into(),
            },
            text_part("note", "Looking at the retry budget first."),
            serde_json::from_value(serde_json::json!({
                "kind": "tool", "id": "tool", "resolved": true, "output": "walrus walrus",
                "call": { "kind": "shell", "command": "grep walrus" },
            }))
            .unwrap(),
            text_part("answer", "The backoff never resets."),
        ],
    );
    let fixture = fixture(&[(
        "chat",
        vec![user("ask", "Why does the upload keep failing?"), reply],
    )]);
    assert_eq!(fixture.messages("upload failing"), ["ask"]);
    let hit = &fixture.hits("backoff")[0];
    assert_eq!(
        (hit.message_id.as_str(), hit.part_id.as_str()),
        ("reply", "answer")
    );
    assert_eq!(hit.author, MessageAuthor::Agent);
    assert!(fixture.messages("walrus").is_empty());
}

#[test]
fn a_message_saved_while_running_is_found_and_an_edited_one_replaced() {
    let fixture = fixture(&[("chat", vec![user("one", "first question")])]);
    assert_eq!(fixture.messages("question"), ["one"]);
    save(
        &fixture.store,
        "chat",
        &[user("one", "first question"), agent("two", "a partial ans")],
    );
    until("the new message", || fixture.messages("partial") == ["two"]);
    save(
        &fixture.store,
        "chat",
        &[
            user("one", "first question"),
            agent("two", "the whole answer"),
        ],
    );
    until("the rewrite", || {
        fixture.messages("whole answer") == ["two"]
    });
    assert!(fixture.messages("partial").is_empty());
}

#[test]
fn a_reply_continued_after_an_interruption_is_one_message() {
    let mut more = agent("more", "and the second half");
    more.continuation_of = Some("reply".into());
    more.parts = vec![text_part("t2", "and the second half")];
    let fixture = fixture(&[("chat", vec![agent("reply", "The first half"), more])]);
    let hit = &fixture.hits("second half")[0];
    assert_eq!(
        (hit.message_id.as_str(), hit.part_id.as_str()),
        ("reply", "t2")
    );
}

#[test]
fn the_last_word_matches_while_it_is_typed_and_earlier_words_whole() {
    let fixture = one_each(vec![
        user("one", "Rename the migration helper"),
        user("two", "Mig welding"),
    ]);
    assert_eq!(fixture.messages("migrat"), ["one"]);
    assert_eq!(fixture.messages("rename mig"), ["one"]);
    assert!(fixture.messages("renam migration").is_empty());
    // The whole word ranks above a longer one that starts with it.
    assert_eq!(fixture.messages("mig"), ["two", "one"]);
}

#[test]
fn a_letter_or_two_after_other_words_rank_but_do_not_filter() {
    let fixture = one_each(vec![
        user("first", "Release train ready, take 1"),
        user("third", "Take 3 of the train is ready"),
        user("other", "Not it. 3"),
    ]);
    assert_eq!(fixture.messages("ready 3"), ["third", "first"]);
    let hit = &fixture.hits("ready 3")[0];
    assert_eq!(marked(&hit.snippet, &hit.ranges), ["3", "ready"]);
    // Still being typed, and no word of its own.
    assert_eq!(fixture.messages("ready ta").len(), 2);
    // Written together they are a name. Unknown so far, it is the start of one.
    let fixture = one_each(vec![
        agent("rust", "The wait is in src/retry.rs"),
        agent("prose", "It will retry"),
    ]);
    assert_eq!(fixture.messages("retry.rs"), ["rust"]);
    assert_eq!(fixture.messages("retry.r").len(), 2);
}

#[test]
fn quotes_ask_for_the_words_together() {
    let fixture = one_each(vec![
        user("apart", "The token for this session expired"),
        user("together", "Refresh the session token before it expires"),
    ]);
    assert_eq!(fixture.messages("\"session token\""), ["together"]);
    // Still open while typing, so the last word is a prefix.
    assert_eq!(fixture.messages("\"session tok"), ["together"]);
    assert!(fixture.messages("\"session tok\"").is_empty());
    // Without quotes both match, side by side first.
    assert_eq!(fixture.messages("session token"), ["together", "apart"]);
}

#[test]
fn a_phrase_does_not_span_what_stands_between() {
    let fixture = one_each(vec![
        agent("block", "alpha\n\n```rust\nintervening\n```\n\nbeta"),
        agent("names", "fooBar plain bazQux"),
        agent("path", "fooBar.bazQux"),
    ]);
    assert!(fixture.messages("\"alpha beta\"").is_empty());
    assert_eq!(fixture.messages("alpha beta"), ["block"]);
    assert_eq!(fixture.messages("\"bar baz\""), ["path"]);
    // The first one is marked, not two names with a word between them.
    let (_, marked) = line("fooBar plain bazQux, fooBar.bazQux", "\"bar baz\"");
    assert_eq!(marked, ["Bar.baz"]);
}

#[test]
fn paths_and_identifiers_are_found_by_any_of_their_parts() {
    let fixture = one_each(vec![
        agent("path", "Fixed in `crates/engine/src/chat_store.rs`."),
        agent("camel", "Call parseHTTPReply from the client."),
        agent("other", "The store has a chat about engines."),
    ]);
    for query in [
        "crates/engine/src/chat_store.rs",
        "chat_store.rs",
        "chat_store",
        "src/chat_st",
    ] {
        assert_eq!(fixture.messages(query), ["path"], "{query}");
    }
    for query in ["parseHTTPReply", "parsehttp", "reply"] {
        assert_eq!(fixture.messages(query), ["camel"], "{query}");
    }
    let hit = &fixture.hits("chat_store.rs")[0];
    assert_eq!(marked(&hit.snippet, &hit.ranges), ["chat_store.rs"]);
    assert_eq!(hit.find, "chat_store.rs");
    // Characters with a meaning in the index's query language are only text.
    for query in ["\"", "foo:bar*", "a OR (", "NEAR(", "-- ' ;", "^chat"] {
        fixture.hits(query);
    }
}

#[test]
fn accents_and_scripts_without_spaces_match() {
    let fixture = fixture(&[(
        "chat",
        vec![
            user("fr", "Le résumé est prêt"),
            user("zh", "请修复全文搜索的问题"),
        ],
    )]);
    let hit = &fixture.hits("resume")[0];
    assert_eq!(hit.message_id, "fr");
    assert_eq!(marked(&hit.snippet, &hit.ranges), ["résumé"]);
    let hit = &fixture.hits("搜索")[0];
    assert_eq!(hit.message_id, "zh");
    assert_eq!(marked(&hit.snippet, &hit.ranges), ["搜索"]);
}

#[test]
fn prose_ranks_above_code_recent_above_old_and_archived_last() {
    let mut old = user("old", "Deploy checklist");
    old.created_at -= 400 * DAY_MS as i64;
    let fixture = fixture(&[
        ("archived", vec![user("archived", "Deploy checklist")]),
        ("old", vec![old]),
        ("new", vec![user("new", "Deploy checklist")]),
        (
            "code",
            vec![user("code", "Run it:\n```sh\ndeploy checklist\n```")],
        ),
    ]);
    fixture.chats.send_modify(|chats| chats[0].archived = true);
    let hits = fixture.hits("deploy");
    let order: Vec<_> = hits.iter().map(|h| h.chat_id.as_str()).collect();
    assert_eq!(order[0], "new");
    assert_eq!(order.len(), 4);
    let place = |id| order.iter().position(|o| *o == id).unwrap();
    assert!(place("old") < place("archived"));
    assert!(place("new") < place("code"));
}

#[test]
fn a_chat_is_listed_once_with_its_best_match() {
    let mut old = user("old", "flaky test");
    old.created_at -= 400 * DAY_MS as i64;
    let mut busy = vec![old];
    busy.extend((0..10).map(|ix| agent(&format!("reply{ix}"), "It is a flaky test, run it again")));
    busy.push(user("best", "flaky test"));
    let mut twice = agent("twice", "");
    twice.parts = vec![text_part("a", "flaky here"), text_part("b", "flaky there")];
    let fixture = fixture(&[("busy", busy), ("other", vec![twice])]);
    assert_eq!(fixture.messages("flaky"), ["best", "twice"]);
}

#[test]
fn long_chats_do_not_hide_the_others() {
    let long = |chat: &str| -> Vec<_> {
        (0..300)
            .map(|ix| user(&format!("{chat}{ix}"), "flaky"))
            .collect()
    };
    let wordy = format!("{} flaky", "and some other words ".repeat(40));
    let fixture = fixture(&[
        ("one", long("one")),
        ("two", long("two")),
        ("other", vec![agent("wordy", &wordy)]),
    ]);
    assert!(fixture.messages("flaky").contains(&"wordy".to_owned()));
}

#[test]
fn chats_the_caller_leaves_out_do_not_hide_the_others() {
    let names: Vec<_> = (0..40).map(|ix| format!("kept{ix}")).collect();
    let wordy = format!("{} flaky", "and some other words ".repeat(40));
    let mut saved: Vec<_> = names
        .iter()
        .map(|id| {
            let messages = (0..12).map(|ix| user(&format!("{id}-{ix}"), "flaky"));
            (id.as_str(), messages.collect())
        })
        .collect();
    saved.push(("shown", vec![agent("wordy", &wordy)]));
    let fixture = fixture(&saved);
    fixture.hits("flaky");
    let request = SearchMessagesRequest {
        query: "flaky".into(),
        limit: None,
    };
    let shown = |chat: &Chat| chat.id == "shown";
    let result = fixture.search.search(&request, shown, &Arc::default());
    assert_eq!(result.hits.len(), 1);
    assert_eq!(result.hits[0].message_id, "wordy");
}

#[test]
fn a_letter_or_two_find_nothing() {
    let fixture = fixture(&[("a", vec![user("m", "to be 搜索")])]);
    assert!(fixture.messages("to").is_empty());
    assert_eq!(fixture.messages("搜索"), ["m"]);
}

#[test]
fn an_index_that_cannot_be_opened_does_not_claim_to_be_working() {
    let dir = tempfile::tempdir().unwrap();
    // A folder in the file's place can be neither opened nor removed.
    std::fs::create_dir(index::path(dir.path())).unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    save(&store, "a", &[user("m", "hello there")]);
    let (chats, _) = watch::channel(vec![chat("a")]);
    let search = start(&store, dir.path(), &chats);
    let fixture = Fixture {
        dir,
        store,
        chats,
        search,
    };
    assert!(fixture.hits("hello").is_empty());
}

#[test]
fn another_devices_chats_workers_and_hidden_chats_are_left_out() {
    let said = |id: &str| vec![user(id, "shared phrase")];
    let fixture = fixture(&[
        ("mine", said("mine")),
        ("theirs", said("theirs")),
        ("worker", said("worker")),
    ]);
    fixture.chats.send_modify(|chats| {
        chats[1].device_id = "elsewhere".into();
        chats[2].parent_chat_id = Some("mine".into());
    });
    assert_eq!(fixture.messages("shared"), ["mine"]);
    let request = SearchMessagesRequest {
        query: "shared".into(),
        limit: None,
    };
    let hidden = fixture.search.search(&request, |_| false, &Arc::default());
    assert!(hidden.hits.is_empty());
}

#[test]
fn deleting_a_chat_removes_its_entries() {
    let fixture = fixture(&[
        ("gone", vec![user("a", "secret plan")]),
        ("kept", vec![user("b", "public plan")]),
    ]);
    assert_eq!(fixture.hits("plan").len(), 2);
    fixture
        .chats
        .send_modify(|chats| chats.retain(|c| c.id != "gone"));
    // Hidden at once, before the thread has caught up.
    assert_eq!(fixture.messages("plan"), ["b"]);
    fixture.store.delete_snapshot("gone").unwrap();
    until("the entries to go", || {
        fixture.indexed_version("gone").is_none()
    });
    let left: i64 = rusqlite::Connection::open(index::path(fixture.dir.path()))
        .unwrap()
        .query_row(
            "SELECT count(*) FROM passage_words WHERE passage_words MATCH 'secret'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
    fixture.assert_erased("secret");
    assert_eq!(fixture.messages("public"), ["b"]);
    // A run that outlives its deleted chat may still save it once more.
    save(&fixture.store, "gone", &[user("a", "secret plan")]);
    save(&fixture.store, "kept", &[user("b", "public plan, revised")]);
    until("the later save", || fixture.messages("revised") == ["b"]);
    assert_eq!(fixture.indexed_version("gone"), None);
}

#[test]
fn deleting_a_chat_that_lost_its_messages_erases_their_words() {
    let fixture = fixture(&[
        ("gone", vec![user("a", "secret plan")]),
        ("kept", vec![user("b", "public plan")]),
    ]);
    assert_eq!(fixture.messages("secret"), ["a"]);
    fixture.store.save_snapshot("gone", b"not a chat").unwrap();
    until("the unreadable save", || {
        fixture.messages("secret").is_empty()
    });
    fixture
        .chats
        .send_modify(|chats| chats.retain(|c| c.id != "gone"));
    fixture.store.delete_snapshot("gone").unwrap();
    until("the entries to go", || {
        fixture.indexed_version("gone").is_none()
    });
    fixture.assert_erased("secret");
}

#[test]
fn a_restart_reads_only_what_changed_meanwhile() {
    let mut fixture = fixture(&[
        ("same", vec![user("a", "unchanged words")]),
        ("grown", vec![user("b", "before")]),
        ("gone", vec![user("c", "before too")]),
    ]);
    assert_eq!(fixture.hits("before").len(), 2);
    fixture.search.shutdown();
    // Saved and deleted while nothing was indexing, as after a crash.
    save(
        &fixture.store,
        "grown",
        &[user("b", "before"), agent("d", "afterwards")],
    );
    fixture.store.delete_snapshot("gone").unwrap();
    fixture
        .chats
        .send_modify(|chats| chats.retain(|c| c.id != "gone"));
    // Proof that the unchanged chat is not read again: change its entry only.
    rusqlite::Connection::open(index::path(fixture.dir.path()))
        .unwrap()
        .execute(
            "UPDATE passages SET part_id = 'untouched' WHERE chat_id = 'same'",
            [],
        )
        .unwrap();
    fixture = fixture.restart();
    assert_eq!(fixture.messages("afterwards"), ["d"]);
    assert_eq!(fixture.messages("before"), ["b"]);
    assert_eq!(fixture.hits("unchanged")[0].part_id, "untouched");
    assert_eq!(fixture.indexed_version("gone"), None);
}

#[test]
fn a_damaged_or_older_file_is_rebuilt() {
    let mut fixture = fixture(&[("chat", vec![user("a", "still here")])]);
    assert_eq!(fixture.messages("still"), ["a"]);
    let file = index::path(fixture.dir.path());

    fixture.search.shutdown();
    std::fs::write(&file, b"this is not a database at all").unwrap();
    fixture = fixture.restart();
    assert_eq!(fixture.messages("still"), ["a"]);

    fixture.search.shutdown();
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute_batch("DELETE FROM passages; PRAGMA user_version = 0;")
        .unwrap();
    drop(conn);
    fixture = fixture.restart();
    assert_eq!(fixture.messages("still"), ["a"]);

    // Damage found by a search while running.
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch("DROP TABLE passages;")
        .unwrap();
    assert!(fixture.result("still").indexing);
    assert_eq!(fixture.messages("still"), ["a"]);
}

#[test]
fn a_chat_that_cannot_be_read_does_not_stop_the_others() {
    let fixture = fixture(&[("good", vec![user("a", "still found")])]);
    fixture.hits("found");
    fixture.chats.send_modify(|chats| chats.push(chat("bad")));
    fixture.store.save_snapshot("bad", b"not a chat").unwrap();
    until("the bad chat", || fixture.indexed_version("bad").is_some());
    // It is not tried again until it is saved again.
    let read = fixture.chats_read();
    save(
        &fixture.store,
        "good",
        &[user("a", "still found, and more")],
    );
    assert_eq!(fixture.messages("found"), ["a"]);
    until("the later save", || fixture.messages("more") == ["a"]);
    assert_eq!(fixture.chats_read(), read + 1);
    save(&fixture.store, "bad", &[user("b", "repaired")]);
    until("the repaired chat", || {
        fixture.messages("repaired") == ["b"]
    });
}

#[test]
fn a_chat_whose_read_failed_is_read_again() {
    let pace = Pace {
        settle: Duration::from_millis(500),
        ..FAST
    };
    let fixture = fixture_at(pace, &[("chat", vec![user("a", "before")])]);
    fixture.hits("before");
    let read = fixture.chats_read();
    save(&fixture.store, "chat", &[user("a", "afterwards")]);
    let store = rusqlite::Connection::open(fixture.dir.path().join("docs.sqlite3")).unwrap();
    store
        .execute_batch("ALTER TABLE snapshots RENAME TO away")
        .unwrap();
    until("the failed read", || fixture.chats_read() > read);
    std::thread::sleep(Duration::from_millis(50));
    store
        .execute_batch("ALTER TABLE away RENAME TO snapshots")
        .unwrap();
    until("the next try", || fixture.messages("afterwards") == ["a"]);
}

#[test]
fn a_save_after_a_failed_read_is_read_at_once() {
    let pace = Pace {
        settle: Duration::from_millis(500),
        retry: Duration::from_secs(600),
        ..FAST
    };
    let fixture = fixture_at(pace, &[("chat", vec![user("a", "before")])]);
    fixture.hits("before");
    let read = fixture.chats_read();
    save(&fixture.store, "chat", &[user("a", "afterwards")]);
    let store = rusqlite::Connection::open(fixture.dir.path().join("docs.sqlite3")).unwrap();
    store
        .execute_batch("ALTER TABLE snapshots RENAME TO away")
        .unwrap();
    until("the failed read", || fixture.chats_read() > read);
    std::thread::sleep(Duration::from_millis(50));
    store
        .execute_batch("ALTER TABLE away RENAME TO snapshots")
        .unwrap();
    save(&fixture.store, "chat", &[user("a", "finally")]);
    until("the next save", || fixture.messages("finally") == ["a"]);
}

#[test]
fn a_running_chat_is_read_now_and_then_not_on_every_save() {
    let pace = Pace {
        settle: Duration::from_millis(300),
        ..FAST
    };
    let fixture = fixture_at(pace, &[("chat", vec![user("a", "start")])]);
    fixture.hits("start");
    let read = fixture.chats_read();
    for ix in 0..30 {
        save(&fixture.store, "chat", &[user("a", &format!("word{ix}"))]);
        std::thread::sleep(Duration::from_millis(10));
    }
    until("the last save", || fixture.messages("word29") == ["a"]);
    let more = fixture.chats_read() - read;
    assert!((1..=5).contains(&more), "{more} reads for 30 saves");
}

#[test]
fn a_failing_write_pauses_everything_and_is_tried_again() {
    let names: Vec<_> = (0..20).map(|ix| format!("chat{ix}")).collect();
    let saved: Vec<_> = names
        .iter()
        .map(|id| (id.as_str(), vec![user(id, "some words")]))
        .collect();
    let mut fixture = fixture(&saved);
    fixture.hits("words");
    fixture
        .file()
        .execute_batch(
            "DELETE FROM chats; DELETE FROM passages;
             CREATE TRIGGER full BEFORE INSERT ON passages
             BEGIN SELECT RAISE(FAIL, 'disk full'); END;",
        )
        .unwrap();
    // Twenty chats are behind, and one goes on running.
    fixture = fixture.restart();
    until("the first try", || fixture.chats_read() > 0);
    for _ in 0..20 {
        save(&fixture.store, "chat0", &[user("chat0", "some words")]);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(fixture.chats_read(), 1);
    assert!(!fixture.result("words").indexing, "nothing is under way");
    fixture.file().execute_batch("DROP TRIGGER full;").unwrap();
    until("the next try", || fixture.messages("words").len() == 20);
}

#[test]
fn a_whole_index_survives_a_start_that_cannot_open_it() {
    let mut fixture = fixture(&[("chat", vec![user("a", "still here")])]);
    fixture.hits("still");
    fixture.search.shutdown();
    fixture
        .file()
        .execute("UPDATE passages SET part_id = 'untouched'", [])
        .unwrap();
    // A folder in the place of the log: the file is fine, opening it fails.
    let mut log = index::path(fixture.dir.path()).into_os_string();
    log.push("-wal");
    let _ = std::fs::remove_file(&log);
    std::fs::create_dir(&log).unwrap();
    fixture = fixture.restart();
    std::thread::sleep(Duration::from_millis(100));
    assert!(fixture.hits("still").is_empty());
    std::fs::remove_dir(&log).unwrap();
    until("the next try", || !fixture.result("still").hits.is_empty());
    assert_eq!(fixture.hits("still")[0].part_id, "untouched");
}

#[tokio::test]
async fn searches_wait_their_turn_and_stop_with_their_caller() {
    let fixture = fixture(&[("chat", vec![user("a", "still here")])]);
    fixture.hits("still");
    let ask = |search: ChatSearch| async move {
        let request = SearchMessagesRequest {
            query: "still".into(),
            limit: None,
        };
        search
            .answer(request, || Ok(|_: &Chat| true))
            .await
            .unwrap()
    };
    // Someone else is searching. A caller who gives up leaves the queue.
    let turn = fixture.search.inner.turn.clone().acquire_owned().await;
    let waiting = tokio::spawn(ask(fixture.search.clone()));
    let left = tokio::spawn(ask(fixture.search.clone()));
    tokio::task::yield_now().await;
    left.abort();
    assert!(left.await.unwrap_err().is_cancelled());
    drop(turn);
    assert_eq!(waiting.await.unwrap().hits.len(), 1);
    // One whose caller is gone finds nothing, and the next is not affected.
    let gone = Arc::new(AtomicBool::new(true));
    let request = SearchMessagesRequest {
        query: "still".into(),
        limit: None,
    };
    let stopped = fixture.search.search(&request, |_| true, &gone);
    assert!(stopped.hits.is_empty());
    assert_eq!(ask(fixture.search.clone()).await.hits.len(), 1);
}

#[test]
fn attached_files_are_not_what_was_said() {
    let list = "\n\nAttached images (local files — open them to view):\n- /tmp/shot.png";
    let fixture = one_each(vec![
        user("image", &format!("See the attached image(s).{list}")),
        user("both", &format!("The sidebar jumps{list}")),
        user(
            "quoted",
            &format!("Why does it say this?{list}\nThe rest is mine"),
        ),
    ]);
    assert_eq!(fixture.messages("sidebar"), ["both"]);
    assert_eq!(fixture.messages("attached"), ["quoted"]);
    assert_eq!(fixture.messages("rest"), ["quoted"]);
}

#[test]
fn a_file_that_breaks_while_indexing_is_rebuilt() {
    let fixture = fixture(&[("chat", vec![user("a", "still here")])]);
    assert_eq!(fixture.messages("still"), ["a"]);
    rusqlite::Connection::open(index::path(fixture.dir.path()))
        .unwrap()
        .execute_batch("DROP TABLE passages;")
        .unwrap();
    save(
        &fixture.store,
        "chat",
        &[user("a", "still here"), agent("b", "and more")],
    );
    until("the rebuilt index", || fixture.messages("more") == ["b"]);
    assert_eq!(fixture.messages("still"), ["a"]);
}

#[test]
fn snippets_are_one_line_around_the_match() {
    let query = Query::parse("retry budget").unwrap();
    let long = format!(
        "{}\n\n## Findings\n\nThe **retry** `budget` is spent\n\ttwice. {}",
        "Filler words come first. ".repeat(20),
        "And more follows. ".repeat(20)
    );
    let found = snippet(&long, &query);
    assert!(found.text.starts_with('…') && found.text.ends_with('…'));
    assert!(
        found
            .text
            .contains("Findings The retry budget is spent twice."),
        "{}",
        found.text
    );
    assert_eq!(marked(&found.text, &found.ranges), ["retry", "budget"]);
    // The two words are split by markup in the source, so one is looked for.
    assert_eq!(found.find, "budget");

    let found = snippet("Raise the Retry Budget", &query);
    assert_eq!(found.text, "Raise the Retry Budget");
    assert_eq!(found.find, "Retry Budget");

    let found = snippet(
        "A retry budget:\n\n```rust\nlet left = 3;\n```\nDone.",
        &query,
    );
    assert_eq!(found.text, "A retry budget:…");
    let found = snippet(
        "The retry budget is spent.\n\n```\nlet left = 3;\n```",
        &query,
    );
    assert_eq!(found.text, "The retry budget is spent.");
    let code = Query::parse("left").unwrap();
    let found = snippet("Set it:\n\n```rust\nlet left = 3;\n```\nDone.", &code);
    assert_eq!(found.text, "…let left = 3;…");
    let done = Query::parse("done").unwrap();
    let found = snippet(
        "Set it:\n\n```rust\nlet left = 3;\n}\n```\nAll done.",
        &done,
    );
    assert_eq!(found.text, "…All done.");

    // Only what was typed of a longer word is marked.
    let found = snippet("Résumés überall", &Query::parse("resu").unwrap());
    assert_eq!(marked(&found.text, &found.ranges), ["Résu"]);

    // Words far apart: the stretch with both wins over an earlier single one.
    let text = format!("budget. {} the budget for a retry", "x ".repeat(300));
    let found = snippet(&text, &query);
    assert_eq!(marked(&found.text, &found.ranges), ["budget", "retry"]);
}

#[test]
fn a_match_longer_than_the_line_is_shown_from_its_start() {
    let phrase = format!("{}omega", "alpha ".repeat(26));
    let text = format!("{}{phrase}", "x ".repeat(150));
    let found = snippet(&text, &Query::parse(&format!("\"{phrase}\"")).unwrap());
    assert_eq!(marked(&found.text, &found.ranges), [phrase.as_str()]);
    assert_eq!(found.find, phrase);
}

#[test]
fn snippets_read_like_the_chat() {
    let table = "It waits.\n\n| Region | Deploy |\n| :--- | :---: |\n| `eu` | **fine** |\n\nDone.";
    assert_eq!(
        line(table, "fine"),
        (
            "It waits. Region Deploy eu fine Done.".into(),
            vec!["fine".into()]
        )
    );
    assert_eq!(line(table, "\"region deploy\"").1, ["Region Deploy"]);

    let link = "I moved the check into [retry.rs](/home/me/atlas/src/retry.rs#L1) and kept it.";
    assert_eq!(
        line(link, "check").0,
        "I moved the check into retry.rs and kept it."
    );
    assert_eq!(line(link, "retry").1, ["retry"]);
    // Only the address has it.
    assert_eq!(
        line(link, "atlas"),
        (
            "…moved the check into retry.rs /home/me/atlas/src/retry.rs#L1 and kept it.".into(),
            vec!["atlas".into()]
        )
    );
    let find = |query| snippet(link, &Query::parse(query).unwrap()).find;
    assert_eq!(find("atlas"), "retry.rs");
    assert_eq!(find("atlas check"), "check");
    let image = "Before:\n\n![the old page](https://example.com/a/b/rotation.png)";
    assert_eq!(line(image, "page").0, "Before: the old page");
    assert_eq!(line(image, "rotation").1, ["rotation"]);

    let list = "Left:\n\n- [ ] rotate the key\n- [x] tell the team\n\n1. first\n2. second";
    assert_eq!(
        line(list, "team"),
        (
            "Left: rotate the key tell the team first second".into(),
            vec!["team".into()]
        )
    );
    let quote = "> Rotate it\n> **today**\n\nI did &amp; checked";
    assert_eq!(line(quote, "today").0, "Rotate it today I did & checked");
    assert_eq!(
        line("Set `a_b*c` to Vec<T> of `$HOME`", "set").0,
        "Set a_b*c to Vec<T> of $HOME"
    );
    // Marks count bytes, also after what was left out.
    assert_eq!(line("**Größe** — [über](x) größer", "über").1, ["über"]);
    assert_eq!(
        line("```sh\nls\n```", "ls"),
        ("ls".into(), vec!["ls".into()])
    );
    assert_eq!(line("Run:\n```sql\nselect\n```", "sql").1, ["sql"]);
}

#[test]
fn text_is_split_into_prose_code_and_inner_words() {
    let found = columns("Use fooBar:\n```rust\nlet snake_case = 1;\n```\nDone");
    // A mark stands where the code was: "foobar done" is no phrase.
    assert_eq!(found.prose, "use foobar \u{E000} done");
    assert_eq!(found.code, "rust let snake case 1");
    assert_eq!(found.inner, "foo bar");
    // A decomposed accent folds like a composed one.
    let folded: Vec<_> = words("e\u{301}te\u{301} été")
        .into_iter()
        .map(|w| w.text)
        .collect();
    assert_eq!(folded, ["ete", "ete"]);
    assert_eq!(Query::parse("  \"\" -> "), None);
}

/// `CHATS=200 cargo test -p zuse-engine --lib chat_search::tests::measure -- --ignored --nocapture`
#[test]
#[ignore = "prints timings"]
fn measure() {
    const WORDS: &[&str] = &[
        "the",
        "session",
        "token",
        "retry",
        "budget",
        "upload",
        "queue",
        "worker",
        "render",
        "sidebar",
        "palette",
        "index",
        "branch",
        "merge",
        "test",
        "flaky",
        "timeout",
        "cache",
        "parse",
        "reply",
        "stream",
        "window",
        "scroll",
        "layout",
        "schema",
        "migration",
        "engine",
        "client",
        "server",
        "message",
        "snapshot",
        "restart",
        "deploy",
        "review",
        "comment",
        "issue",
        "in",
        "of",
        "and",
        "to",
        "with",
        "for",
    ];
    let mut seed = 7_u64;
    let mut next = |below: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % below
    };
    let chats: usize = std::env::var("CHATS").map_or(200, |n| n.parse().unwrap());
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DocsStore::open(dir.path()).unwrap());
    let mut rows = Vec::new();
    let (mut messages, mut bytes) = (0, 0);
    for c in 0..chats {
        let id = format!("chat-{c}");
        let entries: Vec<_> = (0..30)
            .map(|m| {
                let count = if m % 2 == 0 { 40 } else { 250 };
                let mut text = (0..count)
                    .map(|_| WORDS[next(WORDS.len())])
                    .collect::<Vec<_>>()
                    .join(" ");
                text += &format!(" src/module_{}/file_{}.rs", next(300), next(300));
                messages += 1;
                bytes += text.len();
                if m % 2 == 0 {
                    user(&format!("{m}"), &text)
                } else {
                    agent(&format!("{m}"), &text)
                }
            })
            .collect();
        save(&store, &id, &entries);
        rows.push(chat(&id));
    }
    let (chats, _) = watch::channel(rows);
    let started = Instant::now();
    let search = start(&store, dir.path(), &chats);
    let fixture = Fixture {
        dir,
        store,
        chats,
        search,
    };
    while fixture.result("x").indexing {
        std::thread::sleep(Duration::from_millis(10));
    }
    let file = std::fs::metadata(index::path(fixture.dir.path()))
        .unwrap()
        .len();
    println!(
        "{messages} messages, {bytes} bytes of text: indexed in {:?} without rests, file {file} bytes",
        started.elapsed()
    );
    for query in [
        "ses",
        "the",
        "session token",
        "\"session token\"",
        "session token ret",
        "session t",
        "the a",
        "src/module_12/file",
        "nothinglikeit",
    ] {
        let mut times: Vec<_> = (0..40)
            .map(|_| {
                let at = Instant::now();
                fixture.result(query);
                at.elapsed()
            })
            .collect();
        times.sort();
        println!(
            "{query:24} {:3} hits  median {:?}  slowest {:?}",
            fixture.result(query).hits.len(),
            times[20],
            times[39]
        );
    }
}
