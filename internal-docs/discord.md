# Zappers on Discord

Cloud Zappers can be asked for work from Discord. Code: `crates/cloud/src/discord`,
menu: `crates/ui/src/shell/discord_link.rs`.

## The shared bot (default)

1. In a Zapper's menu → Discord, **Connect Discord** opens the browser, where the
   person picks a server and authorizes. One OAuth flow installs the bot and
   identifies the person.
2. They confirm the server and Discord user in the same menu. Finishing the
   browser page alone connects nothing, because a leaked link could be finished
   by someone else.
3. The Zapper is added to that server. Each connected server is a switch in every
   cloud Zapper's menu. Teammates use **Connect my Discord account** once.

Adding a Zapper to a server creates a mentionable role with its name, without
members or permissions. Answers are posted through a webhook with the Zapper's
name and picture.

| Message | Who takes it |
| --- | --- |
| `@Scout fix it` | Scout, in a new thread |
| `@Scout fix it, @Builder review it` | both, in the same thread |
| `@Builder …` in Scout's thread | Builder, given the thread so far |
| untagged, in such a thread or a direct message | whoever was asked last |
| `@Zuse scout …`, or `scout …` in a direct message | Scout |
| `@Zuse …` naming nobody | the only Zapper, or a question with buttons |

Only linked Zuse members can ask. Access and billing/team-computer admission are
checked before opening a thread or queuing work. While a request runs, the bot
reacts with 👀 (falling back to a progress message without Add Reactions), posts
any clarifying question from the Zapper in the thread so a reply answers it, and
swaps to ✅ or ⚠️ when finished. Untagged messages in a thread that mention
another user/role or reply to a human are ignored.
A server belongs to one Zuse workspace; only workspace admins add servers.

Limits: Zappers are not in the member list and cannot be messaged directly (message
the Zuse bot). A custom uploaded picture is not used; the built-in avatar is.
Deleting a Zapper leaves its role in the server, where it does nothing.

## A bot per Zapper (advanced)

**Use your own bot…** takes the token of a bot the owner created. It appears as a real
member and can be messaged directly. People link with a one-time code sent to the bot.

## Setup

1. Apply `0110_discord_zappers.sql`.
2. Create a Discord application. On **Bot**, turn on Message Content Intent; on
   **OAuth2**, add the redirect `https://<cloud>/discord/oauth/callback`.
3. Set `ZUSE_DISCORD_ENABLED=true`, `DISCORD_BOT_TOKEN`, `DISCORD_CLIENT_ID`,
   `DISCORD_CLIENT_SECRET` and `ZUSE_DISCORD_REDIRECT_URI`. With only the first, just
   own bots are offered.

Use one application per environment: two services on one token compete for its
messages. Discord reviews the Message Content intent above 10,000 users. Without
it, requests must mention the bot.
