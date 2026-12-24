# Sender suite driver

`SenderSuiteTests` runs every scenario of the contract's sender suite (`crates/protocol/fixtures/messages/sender-suite`) through the
app's view model against the contract's own `fake-messages` (`$ZUSE_FAKE_MESSAGES`). No scenario is skipped.

What settles an outbox row: only the row's own receipt or refusal. A read of the records never does, so nothing
is taken for sent because a list happened to show it. Sending a row again is safe because the server tells
messages apart by id alone: the same id is the same message, however often it arrives.

A file is uploaded by the driver's own step in front of the outbox, as a phone's files are on the chat's computer
before Send.

`record` as an end state allows one thing in the outbox: the notice that a message was taken back too late and
stands ("already sent"), which is not a message on its way.
