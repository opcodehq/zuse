# Live progress on phones

Running chats on a phone's lock screen and in its widgets while Zuse is closed there. The format is
`crates/protocol/src/phone_progress.rs`; this page says how the parts fit and why.

## The path

```
engine ── report ──▶ cloud API ── push ──▶ APNs / FCM ──▶ phone
  ▲                      ▲
  └── FollowPhoneProgress└── turns of cloud chats (Postgres)
      (phone, key)
```

1. The phone registers with the account's server (`PUT /v1/cloud/phone-progress/phones/{phone}`)
   and gets the picture as the answer. It registers again whenever it comes to the front, a token
   changes or a setting changes.
2. It calls `FollowPhoneProgress` on each computer it is connected to, with a key it made. The
   engine keeps phones and keys in `phone-progress.json` in its data folder.
3. The engine (`crates/engine/src/phone_progress.rs`) reports all chats with something to show, on
   every change and once a minute while one runs. It reports only while a phone follows it, and
   forgets phones the server no longer lists.
4. The server (`crates/cloud/src/phone_progress/`) merges the reports of all computers with the
   person's cloud chats, which it reads from their turns. A worker compares the picture with what
   each phone was last told and pushes the difference.

A chat the lead has written a card for ([interns.md](interns.md#the-lead)) is reported as waiting for
the person, so phones buzz for it like for a question, and one chat buzzes once however many cards
come. Tapping it opens the lead's card on that chat; the link says `waits`, because other links to
the chat should open the chat. A card is news for an hour and then only waits in the lead's chat.
The lead's own turns are left out: it reads along all day.

Nothing is queued: a wake says that something changed, and the worker reads the state of that
moment. A phone that was hard to reach hears only the latest.

## What the server can read

Pairing promises that a computer and a phone talk without Zuse in between, and the titles of chats
on a person's own computers have never reached the server. They still don't: the engine seals each
title for each phone (AES-256-GCM with the phone's key, bound to the chat's id). The server sees
chat ids, states and times. It can read the titles of cloud chats, as before.

A phone with names hidden gets pictures without any titles.

## Never old work as running

- A computer that has not reported for 150 seconds loses its running chats.
- A result leaves after ten minutes.
- An unchanged picture is pushed again every 8 minutes to a Live Activity and to Android. A phone
  that has heard nothing for 10 stops calling it running: the Live Activity goes stale, Android
  removes the notification, and widgets show the time of the last news instead of a clock.

iPhone widgets are only told of news, because iOS limits silent pushes to a few an hour.

## Old apps, computers and servers

- An older computer refuses `FollowPhoneProgress`; its chats stay off the phone.
- An older server answers 404, and the phone's settings say it is not available.
- A server without push keys answers the same way for the platform it has no key for.

## Turning it on

The keys go in `api.env`; see `infra/cloud/PRODUCTION_SETTINGS.md`. Migration 0125 adds the tables.

- **Apple:** in the developer account, under Keys, make one with Apple Push Notifications service
  (sandbox and production). That gives the `.p8` file and its id.
- **Google:** in a Firebase project, add an Android app with the package `com.zuse.sh` and download
  its `google-services.json`. Under Project settings, Service accounts, generate a private key: that
  is the account file. The app has no Firebase setup of its own; it asks the server.
