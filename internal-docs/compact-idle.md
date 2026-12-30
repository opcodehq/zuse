# Compacting idle chats

A provider keeps a conversation cached for a while. Afterwards the next message reads all of it again, which is slow and uses far more of the person's plan. Zuse compacts a long chat shortly before that, or offers to afterwards.

## What Zuse knows, and from where

- **How long the chat is cached.** Each answer's `usage.cache_creation` names the tokens it wrote for an hour and for five minutes. `claude/prompt_cache.rs` adds that to the time the request went out, and `AgentEvent::PromptCache` carries it. The kind of account is never guessed.
- **The same for Zuse's own agent.** Its requests go to the provider directly, so it knows what it asked for: `transport/diagnostics.rs` `keeps` says five minutes for Claude models and thirty for GPT models since 5.6, and `Attempt.cached_until` counts them from the time the request went out, if its usage names cached tokens. Open models promise no time, so their chats get neither.
- An agent that doesn't say gets neither the offer nor the compaction.
- **How full the chat is.** `ContextUsage.tokens`, as the context meter shows it.

Both are saved in the chat's document (`ContextUsage.cached_until`), so they survive a restart.

## Who decides

`engine/src/sessions/compact_idle.rs` on the computer that runs the chat. `long_idle_until` is the only place that says whether a chat qualifies: 100,000 tokens or more, Claude Code or Zuse's own agent, idle, nothing in the background, queued, unanswered or waiting for a usage limit, and not an Intern's chat.

- `WatchCompactIdleOffer` tells clients whether to show the button. They hold no rule of their own. The button sends an ordinary `/compact`.
- `start_compacting_idle_chats` sends `/compact` itself, two minutes before the cache expires and at least a minute after the turn ended. It looks at everything again at that moment. Its turn is marked automatic, like an Intern's own turns, so it neither alerts nor marks the chat unread. An automatic turn is never followed by another compaction, so one that failed isn't tried again.

## How Zuse's own agent compacts

`/compact` is a message like any other until the agent reads it (`Mail::asks_to_compact`): it summarizes, and the turn ends without asking the model anything else. The last two messages stay, or as many as fit a fifth of the chat.

The summary's request begins exactly like the turn before it, tools included, so the provider reads the chat from its cache. Measured on 2026-12-30: leaving the tools out, or another reasoning effort, makes it read everything again. The request says to call no tools; if the model does anyway, the second try has none.

## Timers

Timers live in memory and look at the clock every 30 seconds, because they stand still while a computer sleeps. A compaction whose time passed becomes the offer.

Cloud computers refuse all three methods (`guest_blocked`), and clients don't ask them, so nothing wakes one.
