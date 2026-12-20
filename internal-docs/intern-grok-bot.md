# What Intern can borrow from Grok Bot

Reviewed December 12, 2026 against Zuse `245473b1`. This compares published product behavior. The sources do not establish how Grok routes messages internally or how often its models follow the documented style.

## Product comparison

| Grok Bot behavior | Intern application |
| --- | --- |
| [A continuous conversation across devices, with bots exchanging project context and assigning ownership](https://grok.com/news/introducing-grok-bot) | Keep one coordinator per Intern. Use the issue as the durable record and its linked thread for implementation. Searching by issue and objective helps users find the existing branch before delegating again. |
| [Compact quotes, readable names and short answers in Slack](https://grok.com/product/bot/changelog) | Show who and what a reply answers. Pin the selected report through live updates. Lead with the result and use extra structure for separate outcomes. |
| [Routines run on a schedule or an event and show their results alongside work](https://grok.com/news/designing-grok-bot) | Give automatic events a reviewable history. Acknowledging an event means the coordinator processed it. An issue still needs its own completion evidence. |
| [Filtered triggers, paused runs after connection failures and bounded bot exchanges](https://grok.com/product/bot/changelog) | Show the follow-up allowance, keep stop and hold decisions authoritative, and group bursts of reports. For external triggers, filter before starting a model turn. |
| [Learning routines through demonstration and correction](https://grok.com/news/introducing-grok-bot) | Offer an editable draft from a successful issue, its checks and the user's corrections. Keep project rules separate from observations in NOTES.md. |
| [Group conversations and handoffs between bots](https://grok.com/news/introducing-grok-bot) | Prefer an explicit handoff containing the issue, owner, artifact and unresolved question. Cross-project sharing needs a user-visible destination and access check. |
| [Slack thread continuity and private conversation boundaries](https://grok.com/product/bot/changelog) | Preserve the Slack channel and thread for follow-ups. Make posting a summary to a broader audience an explicit action. |
| [Cost per run, connector recovery, deliverables and approval limits](https://grok.com/product/bot/changelog) | Link a run to its PR, diff or Drive file and show cost and the reason a retry stopped. Retain explicit merge approval regardless of prior successful runs. |

## What changed here

The shared engine preserves the exact quoted message while keeping one level of replies. It sends at most 24 automatic events in one turn, sharing 48,000 summary characters so a full batch can still include 2,000 per event. Additional events remain available for later turns. Event receipts for a batch commit together. Coordinator guidance asks for concise answers and one update per meaningful change.

The desktop issue view keeps the description, status, linked work and conversation visible. Details reveals optional fields and linking controls. A reply quotes the selected message even when another worker posts.

The desktop **Send to Intern** action uses [project automations](automations.md) for schedules, trigger matching, limits, receipts and history. A durable event reaches the current coordinator even after Fresh conversation. Paused, stopped and archived targets skip the run. Removing the project prevents further delivery. The automation reports delivery while the Intern tracks the work.

## Next implementation priorities

1. **Routine discovery.** Show the project's saved automations on the Intern itself and offer shortcuts to the existing editor. Start with a failed-check trigger and a weekday review digest.
2. **Run outcomes.** Correlate each trigger with its issue and worker reports. Show queued, running, waiting, failed or finished separately from acknowledgement. A failed check repeated for one commit should update the existing issue. A new commit should permit another check. Report recovery once.
3. **Quieter delivery.** Test reconnect, two simultaneous workers and a late reply after release. Measure repeated updates per issue and wrong-thread corrections before changing notification defaults.
4. **Reusable instructions.** Let the owner review a proposed routine, its repository scope, trigger, permissions and sample output before enabling it. Keep external side effects explicit. Shopping, voice calls and general-purpose computer control have lower priority for a repository coordinator.
