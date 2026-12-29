### Changed

- An approval can cover a whole kind of action, not just the one command: a command such as `git show`, all commands, files in the project, one folder or anywhere, a tool, all tools of a server, or a website. Pick it on the card, then allow it with one click for this chat or always. Commands, files and websites hold in every worktree and for every agent. It also answers matching prompts that already wait. "Approve for me" remembers your answers too.
- Approval cards are easier to read. They say what the agent wants, such as "Read this file?", with only the file, command or address below it, not the raw request.
- A chat an agent creates starts with that agent's own access, not with "Ask for approval". Only a chat with Full access can create one with Full access.

### Fixed

- Full access never asks for approval, whoever starts the turn: you, another chat's agent, an automation, a CI repair or a voice call. Before, a turn started by another chat could bring the prompts back, and they stayed for the messages after it.
- A chat an agent creates on the same computer, for the same agent, uses the account picked for the chat that created it. Before, it ran on the computer's own login.
- A command or message that only mentions a word like "login" or "credentials" can be allowed for good. Below Full access, reading keys, `.env` files and signing in still ask each time.
