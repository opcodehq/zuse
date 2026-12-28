# Compacting idle chats

Claude keeps a conversation cached for a while. Afterwards the next message reads all of it again, which is slow and uses far more of the person's plan. Zuse compacts a long chat shortly before that, or offers to afterwards.

## What Zuse knows, and from where

- **How long the chat is cached.** Each answer's `usage.cache_creation` names the tokens it wrote for an hour and for five minutes. `claude/prompt_cache.rs` adds that to the time the request went out, and `AgentEvent::PromptCache` carries it. The kind of account is never guessed. An agent that doesn't say gets neither the offer nor the compaction.
- **How full the chat is.** `ContextUsage.tokens`, as the context meter shows it.

Both are saved in the chat's document (`ContextUsage.cached_until`), so they survive a restart.

## Who decides

`engine/src/sessions/compact_idle.rs` on the computer that runs the chat. `long_idle_until` is the only place that says whether a chat qualifies: 100,000 tokens or more, Claude, idle, nothing in the background, queued, unanswered or waiting for a usage limit, and not an Intern's chat.

- `WatchCompactIdleOffer` tells clients whether to show the button. They hold no rule of their own. The button sends an ordinary `/compact`.
- `start_compacting_idle_chats` sends `/compact` itself, two minutes before the cache expires and at least a minute after the turn ended. It looks at everything again at that moment. Its turn is marked automatic, like an Intern's own turns, so it neither alerts nor marks the chat unread. An automatic turn is never followed by another compaction, so one that failed isn't tried again.

Timers live in memory and look at the clock every 30 seconds, because they stand still while a computer sleeps. A compaction whose time passed becomes the offer.

Cloud computers refuse all three methods (`guest_blocked`), and clients don't ask them, so nothing wakes one.
