# Database traffic that grows with time instead of with changes

PlanetScale bills every byte the database sends the server. It must follow what
changed, never how long apps stay open or how many computers an account has.

## Occurrences

| Date | What happened | Cause | Fix |
|---|---|---|---|
| 2026-12-25 | 1.21 TB sent in December ($75), almost all for one person. One minute with two open apps: 100 MB. The database also neared its CPU limit: these reads were half its work. | Every open app's event connection asked every 10 s which computers its person may see, and read the whole `request_config` of all 230 of them (5.2 MB) for a check that needs three small settings. The chat list read the same rows whole on each change hint. | Both read `store::computers::AccountComputers`: rows held in memory, and the database sends only those that changed. Personal accounts skip the 10 s check: only an event can change its answer. |
| 2026-12-25 | Staging's billing worker read 9 GB a day. | Each settlement pass read the whole settings of every provider machine, to compare them later. | It reads the owner, the provider connection and a fingerprint. |
| 2026-12-25 | A Mac that was only switched on cost about 60 statements a minute per offered task, day and night. | Its connector offers, claims and waits every 8 s, and each request used up a proof, looked up the enrollment and asked for work in the database. | `routes::bridge_tasks::quiet::Quiet`: until a computer request changes, the answer comes from memory; an offer is written once in 40 s. |
| 2026-12-25 | An app with an unfinished setup checklist read the base computer every 10 s: every saved version with its whole recipe, and two whole image rows. | The view was built from full rows on each read. | The view is held per account and read again when a version, an image or a repository changed; only the fields shown leave the database. |
| 2026-12-25 | The Slack and Discord workers ran eight clean-up deletes every 2 s with nothing to clean. | The clean-up was part of each look for work. | It runs once a minute. |
| 2026-12-26 | Each message, progress update and permission check read the chat's whole row (30 KB): 2.5 million reads in a month for 2,000 changes. | About 50 places selected `to_jsonb(w)` by id. | All read `db::chat_row`: the row is held, and the database sends it only when it is another version. The read and its lock still happen each time. |
| 2026-12-26 | Opening a chat with one new message read its last 64 messages again, up to 1 MB. | The page was selected whole, also right after this server had written it. | `db::chat_messages`: messages written or read are held encrypted, and the database sends only the others. |
| 2026-12-26 | An open chat still cost 30 KB every few seconds after the fix above. | The computer panel's permission check selected `request_config` by id, a form the source check did not know. | It reads `db::chat_row`; the check now refuses both forms. |
| 2026-12-26 | The billing worker read 428 usage reports with their billing periods again in every pass, about 3 MB each time, and never finished one. | See the free-plan row in [machine-cost.md](machine-cost.md): work that can never succeed was put back as "try again soon". | The periods are accepted, so each report is settled once. |
| 2026-12-26 | Each list of a person's workspaces asked the database about 120 questions: for some 60 tables, whether it exists and whether the account has a row in it. | A loop over the tables of the old personal space, one statement each. | Two statements for all tables. |
| 2026-12-26 | With large reads gone, thousands of tiny answers were most of the traffic: about 40 statements a second for one person with two apps open. | Every request for a team workspace asked again whether tables exist before asking about its deletion, membership, seat and plan. | The answer "this table exists" is remembered (`db::schema::present`); the plan check asks about all its tables in one statement. |
| 2026-12-26 | The billing worker sent about 3,700 questions in every hourly pass, about 1.2 MB, to settle nothing. | It asked about each machine and day of the last 41 days on its own. | One statement per day; a machine that is not ours is looked up once per pass. |
| 2026-12-27 | An idle server read 77 KB in 50 s, 4 GB a month, with no app open. | Fixed timers beside the wake-up signal every other loop uses: Slack and Discord delivery took a lock and asked for work every 2 s, the pull request loop asked nine questions every 10 s, and a check for Intern thread reports every second kept the whole runtime worker, with its big due-time query, running every second. | They sleep until their next known due time and are told of new work (`db::wake::Sleeper`, migration 0124). |

## Invariants

| ID | Invariant | Guard | Status |
|---|---|---|---|
| EGRESS-1 | Reading an account's computers again sends only those that changed since: none for an unchanged account, whatever its size, and any update counts, also one that forgets the row's revision. Memory held is capped. | `store::computers::tests::only_computers_that_changed_are_sent_again` (Postgres, ignored by default), `db::held::tests::the_account_read_longest_ago_makes_room` | ADDED |
| EGRESS-2 | A settlement pass never reads a machine's whole settings. | `billing::settlement::tests` settle through the fingerprint; no byte budget is asserted | ADDED |
| EGRESS-4 | An open web page with nothing new asks the server for nothing, and one change elsewhere causes one read. | `apps/web-solid/e2e/hosted-chats.mjs`, step "an open page asks for nothing until something changed" | ADDED with the web change |
| EGRESS-5 | A connector with nothing to do is answered from memory until a request, grant or enrollment changes; a proof accepted there is used up for every path. Limit: the memory is one process's, so for two minutes after a restart a captured proof with its access token could be sent once more. | `routes::bridge_tasks::quiet::tests` | ADDED |
| EGRESS-6 | An unchanged base computer is not read again. | `project_caches::user_images::worker_tests::an_unchanged_base_computer_is_answered_from_memory` (Postgres, ignored by default) | ADDED |
| EGRESS-7 | A chat's row is sent once per version, and the answer is always what the database has, inside a transaction, after one that was given up, and after waiting for a lock. | `db::chat_row::tests` (one Postgres, ignored by default; one source check that nothing reads the row past it) | ADDED |
| EGRESS-8 | Opening a chat sends only the messages this server neither wrote nor read; which messages a page has is always the database's answer. | `db::chat_messages::tests::only_messages_that_changed_are_sent_again` (Postgres, ignored by default) | ADDED |
| EGRESS-9 | Whether an account still has an old personal space takes two statements, however many tables there are. | `personal_migration::tests::concurrent_calls_make_one_organization_and_move_every_listed_table` checks the answers (Postgres, ignored by default); the number of statements is not asserted | ADDED |
| EGRESS-10 | A settlement pass asks once per day of reports which are still open. | `billing::settlement::tests` settle through it; the number of statements is not asserted | ADDED |
| EGRESS-12 | A closed day is settled when it closes and once more when the next one closes, then no pass asks about it again. Before, every pass asked about every day since billing began (41 on 2026-12-26), and a machine without a plan made it repeat every few minutes. | `billing::settlement::tests::boxd_reports_settle_periods_old_machines_manual_caps_and_atomic_retries`, last part (Postgres, ignored by default) | ADDED |
| EGRESS-13 | A loop with nothing due asks nothing until a notification or its next due time: at most once in 5 minutes. | `db::wake::tests::a_loop_without_work_sleeps_until_told_of_some` | ADDED |
| EGRESS-14 | Every Slack or Discord step and thread report that appears or becomes due earlier wakes its loop, and one that is put off does not. | `infra/cloud/tests/database.py`, `test_message_work_wakes_its_loop_once_and_never_by_being_put_off` | ADDED |
| EGRESS-3 | An idle open app costs the database almost nothing. Spec: hold two event connections open for a minute on an account with 200 computers and assert the bytes the server's connections received stay under 100 KB. | none | MISSING |

## Before you write a query, read this

1. Never select `to_jsonb(w)` or `request_config` for more than one computer. Lists and checks over an account's computers use `AccountComputers::rows`; permission checks in SQL use `access::PERMISSION_CONFIG`. One chat's row is read with `db::chat_row`.
2. Whether a table exists is asked with `db::schema::present`, never with a statement of its own on a pool.
3. A loop over a table of work sleeps with `db::wake::Sleeper` or is a source of `runtime::due`, never on a fixed timer. Anything else on a timer or per open connection: ask what it costs per app per day. 5 MB every 10 s is 45 GB a day.
4. Measure on the server, not by guessing: `ss -ti` inside the API container shows `bytes_received` per database connection; two samples a minute apart name the busy one.
