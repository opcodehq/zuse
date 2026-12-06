# Glossary

Names for the modules and ideas that recur across Zuse, so code, docs and reviews use one word for each.

- **Live list**: one of a computer's lists (chats, projects, running work) held in memory on a phone and kept current by a single watch that carries only changes. `apps/ios/Sources/ZuseCore/LiveList.swift`.
- **Chat window**: the newest stretch of a chat that a viewer has loaded. It opens at 32 messages or 64 KB and grows backwards as the reader scrolls up; the computer always keeps the whole chat.
- **Resume hint**: a fingerprint of the chat window a viewer already has. When the computer's copy matches, it sends only what is missing; when it doesn't, it sends the window again.
