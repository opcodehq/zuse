# Glossary

**Cloud computer**: A hosted working environment with files and compute shared by its conversations.

**Conversation**: A message history and agent session on a computer. Multiple conversations on the same computer share its files.

**Cloud thread**: Work on a separate cloud computer, with its own checkout and conversations.

**Cloud preview**: A private HTTPS link to an app running on a cloud computer. Access ends when the app stops or the computer's authorization expires.

**Publication**: A versioned site or file copied from a cloud computer into private storage. Its link keeps working while the computer sleeps; account permissions control private and public access.

**Agent orchestration**: Discovering agents, assigning work, exchanging messages, and collecting results across conversations and cloud threads.

**Durable command**: An accepted request whose identity and outcome can be recovered after a connection loss or restart.

**Live list**: One of a computer's lists (chats, projects, running work) held in memory on a phone and kept current by a single watch that carries only changes.

**Chat window**: The newest stretch of a conversation that a viewer has loaded. It grows backwards as the reader scrolls up; the computer keeps the whole conversation.

**Step summary**: A finished tool call reduced to what names it (its kind, its subject, its line counts). A phone loads these with a chat window and reads a step in full when it is opened.

**Resume hint**: A fingerprint of the chat window a viewer already has, so the computer sends only what is missing.

**Connection owner**: The one module that decides when a phone opens, checks and replaces its connection to a computer. Everything else only reports what happened.

**Standby socket**: A second connection a paired link opens when the current one goes quiet, so the session can move over without waiting for a timeout.

**Computer connection**: Everything a phone holds for one computer: its connection, its live lists and how it is doing. Each saved computer has one, side by side.

**Focus**: The computer connection the open conversation uses. Opening a conversation on another computer moves it there.
