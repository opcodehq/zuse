# Changelog

## 0.31.0 - 2026-12-30

### Added

- Check spelling and Auto-correct for your messages. On desktop, download the English dictionary (1 MB) in Settings → General → Composer to use them; until then nothing changes. Right-click an underlined word for suggestions or to add it to your dictionary.
- Zuse can compact a long Claude chat around the time Claude stops keeping it cached, so coming back to it is faster and uses less of your plan. By default a Compact button appears in the message box when you return, and asks before it does anything. Settings, General can do it before the cache expires instead, or never.
- Long chats with Zuse's own agent can be compacted: type `/compact`, or let Zuse offer it or do it once a chat sits idle, as it does for Claude Code. Settings, General decides when.
- Cloud agents can test your app on their desktop and put the video on the pull request, with chapters and what passed or failed. It needs a cloud computer with the new base image.
- Dictate without an account, on the desktop and in the web client. Your computer turns speech into text with a speech model you download once, or with Apple's speech recognition on macOS 26, and the audio stays on it. Codex is still a choice in Settings → Voice.
- Teach dictation your own words. Add a name or term in Settings → Voice, and it is written your way, also when dictation hears a word that sounds the same.
- Press the microphone once to start dictating and again to stop, or hold it while you talk. The shortcut works the same way.
- `zuse doctor` checks an installation and says how to fix what is wrong: the version, the engine, the data folder, disk space, each agent and its sign-in, Git and GitHub, remote access, the background service and WSL. It changes nothing, and its report is safe to post in a bug report.
- Settings → Diagnostics shows what Zuse is running on this computer or a connected one: agents, their commands, MCP servers, terminals and dev servers, with the processor and memory each used in the last five minutes and the chat it belongs to. You can stop any of them there. The page also lists recent errors and runs the same checks as `zuse doctor`. A connected computer needs this version too.
- Send Zuse's traces and metrics to your own OpenTelemetry collector: turns, tool calls, model time, queue time, tokens and cost, by agent and model. It is off until you set an address in Settings → Diagnostics or with the standard `OTEL_EXPORTER_OTLP_*` variables, and never sends prompts, replies, file contents or file names.
- Edit from here: go back to a message you sent, change it and continue from there. The agent forgets what came after, and in a worktree Zuse can put your files back too. Undo works until you send something new. On desktop and the web, for chats on your own computers.
- Hide sensitive text while you share or record your screen. Turn it on in Settings → General, from the palette or with Cmd+Shift+H (Ctrl+Shift+H on Windows and Linux). It covers keys, passwords, email addresses, IP addresses and amounts of money in chats, terminals, files, diffs and settings, and pairing links and their QR codes. Copying, sending and saving still use the real text. A closed eye in the top right corner shows that it's on. Click it to show the text again.
- Interns can change their own name, character, color, identity and purpose. Your rules and thread rules stay yours to edit.
- Search an Intern's files, and see when each one was last saved.
- Zuse updates itself when you installed the DEB or RPM, without asking for your password. The first version with this still has to be installed by hand.
- When a tool from an MCP server brings its own interactive view, you see and use it in the chat, under the tool call. It works with Claude Code and Codex, on desktop and web. The view runs in a sandbox and asks before it changes something, writes a message, opens a link or saves a file.
- Mobile: choose which Claude Code or Codex account a chat uses, from the model picker, when you have more than one signed in.
- Mobile: drag pictures and files from another app onto a chat or a new chat to add them to your message.
- Mobile: visuals an agent draws show in the chat, with working tabs, sliders, switches and buttons, and charts you can tap for exact values. 3D scenes still open on your computer.
- Mobile: pictures and web pages in an agent's reply show where the reply mentions them. A picture that is on the web opens in your browser instead of loading by itself.
- Keep keys in 1Password: enter a reference like op://vault/item/field for a provider key, an agent's environment, an MCP server or a secret an agent asks for. Zuse reads it when an agent needs it and never saves the key.
- Click an image in an agent's drawing, behind a tab or not, to open it full size and zoom in. Arrow keys step through the images shown together on desktop.
- Web app: images in agents' drawings now show, instead of a note to open the desktop app.
- Web app: every image you open can be zoomed and dragged: attachments, generated images, drawings and pictures in the Files panel.
- Installed from the AUR, Zuse shows the command that updates it instead of a download link. Homebrew, winget and AUR packages are ready and will be published soon.
- Paste an API key into the message box and it becomes a chip with its name. The key stays out of the chat: the computer that runs the agent keeps it in a private file for 24 hours, and the agent is told where. Choose Paste as text on the chip, or paste with Cmd+Shift+V (Ctrl+Shift+V on Windows and Linux), to send it as text.
- Share into Zuse: send text, links, pictures and files from any app on your phone to a chat, or start a new one. Nothing is sent until you tap send.
- Live progress: see how far your agents are on your phone's lock screen and in widgets while Zuse is closed: the steps that are done, the one they are at, and when one needs you. You can hide the names or turn it off. Your computer needs this version too.
- Widgets from agents: ask for one, such as "a widget with my open pull requests". It shows in the chat, and you can put it on your phone's Home Screen.
- Prompt links: share a link that opens Zuse with a message already written, in the app or the browser. It opens as a draft and nothing is sent. **Copy prompt link** is in the command palette and on messages you sent.
- Attach files or paste pictures when you answer an agent's question. Each question keeps its own files, and they stay in the chat with your answer.
- Review a pull request in Zuse on desktop and web: comment on lines, reply, resolve threads, then approve or request changes. Your comments stay drafts on your computer until you send them, and Viewed files match GitHub.
- Operator alerts of the hosted server can be sent to one person as a Slack direct message (`ZUSE_OPERATOR_ALERTS_SLACK`). Two new ones: the computer provider's account is nearly full, and an account with a plan has not started a chat for a day.
- Share a link to a chat that runs on your computer. Choose Share in the chat's header, then let anyone with the link watch, or only people you add, who sign in with their email. They watch live in a browser and can't write. They see messages, file paths, commands, searches and web addresses, never command output, file contents or attachments. The chat is encrypted with a key that is only in the link.
- See who is watching a shared chat, right on its Share button. A link works for 24 hours unless you pick another time, and you can add more, up to 30 days ahead. While your computer is off, people see the last copy. Stop sharing ends the link and deletes that copy.
- Zuse updates itself on Windows, as it does on macOS and Linux: it downloads a new version in the background and installs it when you restart or quit. The first version with this still has to be installed by hand.
- Wrapped 2026: your year with agents as posters and office paperwork, from the tokens they got through and an expense report to your agent style. Post, copy or save any card. Open it from the card in the sidebar until mid January, or any time from the command palette. It counts your connected computers and uploads nothing.
- Set the price of a model that Usage lists as unpriced, per million input, output and cached tokens, or say it costs the same as another model. Your totals and history use it at once, and you can remove it again. On the desktop and the web.
- `zuse usage` shows this computer's tokens, estimated cost and plan limits in the terminal. Choose the days with `--since` and `--until`, or get JSON for scripts with `--json`.
- Let Zuse write the commit message in the Git panel, and the title and description in Create pull request. It follows your template, recent commits and your own instructions, and only fills in the fields. Choose the model in Settings → General → Writing.

### Changed

- An approval can cover a whole kind of action, not just the one command: a command such as `git show`, all commands, files in the project, one folder or anywhere, a tool, all tools of a server, or a website. Pick it on the card, then allow it with one click for this chat or always. Commands, files and websites hold in every worktree and for every agent. It also answers matching prompts that already wait. "Approve for me" remembers your answers too.
- Approval cards are easier to read. They say what the agent wants, such as "Read this file?", with only the file, command or address below it, not the raw request.
- A chat an agent creates starts with that agent's own access, not with "Ask for approval". Only a chat with Full access can create one with Full access.
- Long chats read cleaner. Compactions fold away with the rest of the work instead of piling up as empty lines. The summary says how often the chat compacted, and each one shows in place when you open it.
- Work that a usage limit or a background task splits up now counts as one turn: its time is added up and shown once, at the end. Copy takes the replies you see, without the folded notes.
- On the web, a usage limit or an error in a chat is now one quiet line, as in the desktop app, instead of a red box.
- A compaction in a chat shows how large the chat was before and after. The web client draws it as its own line, like the desktop app.
- When Zuse's own agent summarizes a long chat, it reads the chat from the provider's cache, which is faster and uses less of your plan or credits.
- A cloud thread your Intern finished is archived two days later, and its computer is backed up and removed. You can still read it or unarchive it, and it comes back by itself when your Intern sends it more work.
- After you pay $1 for the first week of Cloud, Zuse says it is paid and until when, with nothing else to press. Paying for the monthly plan early now says $20 on the button and asks on its own page before it charges.
- Allowed models opens as a palette like the repository picker: search, check single models or a whole provider, and see how many are allowed. Unchecking the last model no longer allows every model.
- The Intern panel has a new look. Its Overview opens in the Intern's own color, with what needs you and how much is done in big numbers, then what it is working on.
- Work shows progress at the top and keeps your issues grouped by status.
- Drive shows what each of an Intern's documents says, the files saved last, and a tile for every folder. A folder opens as its own page, newest files first.
- Click the cup in the sidebar to see which chats keep the computer awake and how long each has been working, and to choose when Zuse does that. A small icon beside each switch explains it. It used to open the top of Settings, where the choice was out of sight. The cup steams while a computer is kept awake.
- The help menu and the buttons at the foot of the sidebar use one matching set of solid icons, at one size.
- The merge queue no longer updates a branch and runs its checks again just because the base branch moved on. A pull request merges once its checks pass and it has no conflicts. Repositories that require up-to-date branches still get them, and stacks are still rebased.
- A pull request being merged, closed or reopened no longer adds a message to the chat that owns it. You can still turn it on for a pull request from its menu.
- A pull request shows only the review comments that are still open. Outdated and resolved ones wait behind one line, such as "6 outdated · 1 resolved", and the counts and Fix no longer include them.
- Reply, Address and Resolve are on every open review comment. Address puts that comment in the message box, and "Add open to chat" adds all the open ones, without sending anything. On phones, outdated comments now start closed.
- In a Cloud chat, the model menu lists each model once. A model your own account has runs on it, and "Pay with" beside the list switches it to credits. Models only credits pay for come last.
- When this chat can't run a model on your account, picking it opens a new chat that can.
- When a model is busy, Zuse waits and asks it again for up to five minutes instead of ending the turn. The chat says "The model is busy. Trying again…" meanwhile.
- The Git panel puts the changed files, the message and one main button on a single card, and Create pull request shows where the branch goes above the title and description. The panel is open when you open Diff.
- Diff opens on everything the branch adds, committed or not. Before, it opened on uncommitted changes and looked empty once the work was committed.

### Fixed

- Full access never asks for approval, whoever starts the turn: you, another chat's agent, an automation, a CI repair or a voice call. Before, a turn started by another chat could bring the prompts back, and they stayed for the messages after it.
- A chat an agent creates on the same computer, for the same agent, uses the account picked for the chat that created it. Before, it ran on the computer's own login.
- A command or message that only mentions a word like "login" or "credentials" can be allowed for good. Below Full access, reading keys, `.env` files and signing in still ask each time.
- Long cloud chats on credits cost much less. Text the model already read earlier in the chat is charged at the lower price for it.
- On Windows and Linux, Ctrl+C copies the text you selected in a Word document or a book.
- Account limits show your current usage. They could stay days old, with nothing saying so, once a chat had renewed an account's login or the login had expired. A number that can't be updated is dimmed and says why.
- When a Claude chat reaches its session or weekly limit, the account shows it at once. A limit that has reset since the last check is no longer shown as used.
- Refresh in the accounts list checks again and shows that it's working. A click could be dropped while the page was loading something else. When the provider asks Zuse to wait, the account says for how long.
- A spreadsheet no longer opens as an empty grid that only fills in once you move the mouse.
- In a Word document, lists inside lists are indented and pictures keep their shape. A long title above a table in a spreadsheet no longer makes its column very wide.
- Files panel: deleting, renaming and moving files and folders works again. Every attempt stopped with "File operation cancelled after switching sessions" and changed nothing.
- Files panel: a folder can be deleted, renamed or moved right after something inside it changed.
- If an early payment for Cloud is declined, your first week stays on. If you cancel before the first month was ever paid, it is not collected later.
- A full refund of the current month ends Cloud right away, and the plan doesn't renew.
- Replies from open models on credits or the Unlimited add-on, such as Kimi, GLM and Qwen, no longer miss their first word or two.
- Pages from another computer's `localhost` load again instead of showing an
  empty response. Update Zuse on the computer that runs the server.
- Settings → Git & pull requests takes effect. Cloud chats commit and open pull requests as the commit author you chose, and read your settings again as each turn starts. Pull requests open ready or as a draft as set, and those a cloud chat writes a description for link back to it. New branches use your prefix, in the cloud and on your computers; naming them after the chat or at random applies on your computers.
- Pull requests no longer drop out of the merge queue with “Left the queue · view” on computers with an older GitHub CLI, such as the one Ubuntu ships. If the GitHub CLI is ever too old for something Zuse asks, Zuse says so.
- iPhone: the message box stays open when you open the model picker while writing.
- Mobile: pull request comments and descriptions show folding sections, callouts, checkboxes and tables the way GitHub does, instead of stray tags and symbols.
- iPhone: the chat list shows which chats are working, waiting for your answer or stopped by an error. Android marks them the same way, and no longer shows a chat as working once its computer is out of reach.
- Mobile: messages from other chats, merge conflict and check briefs, quoted replies, diff comments and GitHub or Slack activity show as small labels above the message, as on desktop, instead of the instructions written for the agent. Tap one to open the chat, the pull request or what the agent was given.
- Android: pictures you attach show as thumbnails that open full screen, instead of as file names.
- iPhone: visuals and pictures stay at the place in the reply where the agent put them.
- A message no longer fails because the list of ChatGPT or SuperGrok models can't be read for a moment, such as right after a cloud computer wakes up. It runs on the model you picked.
- A GitHub note that only waits for the next turn no longer makes the chat look like the agent is working.
- Web app: an image an agent links to in its reply opens with a click. Before, most of these links did nothing.
- Notices in the browser no longer cover the model picker and Send. They show at the top right, as in the app.
- An Intern's thread whose cloud computer could not start no longer says it is working. It shows as failed, and opening it says why.
- Stop on a model that runs on Zuse credits ends the answer at the model too. You pay for what was written until then, not for the rest of the answer, and the credits held for the rest are free again at once.
- After Stop, Zuse's own agent remembers what it had written, so you can ask about it or tell it to go on.
- A cloud computer that reached its daily limit for Zuse credits says so. It used to say the model was overloaded.
- Web: a form that opens no longer moves the cursor out of the field you already clicked, so what you type stays in one field.
- In the web client, Escape closes the dialogs in Settings.
- Branch changes no longer include other people's work when your local copy of the base branch is out of date. On the base branch itself, they show what isn't pushed yet.
- On the web, an open menu keeps its highlighted row when its contents refresh, so Enter still chooses it.

## 0.30.3 - 2026-12-28

### Added

- Zuse keeps your computer awake while a chat works, so a long run is not cut off when you walk away. By default it does so only while plugged in. A cup in the sidebar names the chat, and Settings, General has the choice. On macOS, Windows and Linux, in the app and under `zuse serve`.
- Word documents, Excel spreadsheets and EPUB books open in the Files panel, read-only, from any connected computer. A spreadsheet has a tab for each sheet and shows its first 10,000 rows and 256 columns. A book has a list of its chapters.
- A help button next to Settings: email us, join the Discord, book a call, find us on X or report a bug, with the docs and keyboard shortcuts below. A bug report becomes a GitHub issue without leaving the app, from your own GitHub account. The app log goes along only if you switch it on, and you see exactly what is posted.
- Connecting Claude Code or Codex links to a guide with every step and pictures.
- Zuse has a tray icon on Windows and Linux, with the same menu as in the macOS menu bar. The menu shows what needs you first, then the chats that are working, then three recent ones. Your Interns are in a submenu, except on Linux, where Interns opens them in Zuse. When you close the last window on Windows or Linux, Zuse stays in the tray and your agents keep working until you choose Quit Zuse. On Linux this needs a desktop that shows tray icons, such as KDE Plasma or Ubuntu. On every system, Zuse now also alerts you about your agents while no window is open.
- `zuse daemon` works on Windows: Zuse runs in the background from when you sign in, starts again after a crash and restarts itself when you update. `zuse daemon logs` shows the service log on every platform.

### Changed

- Attach files of any size to chats on this computer or your other connected computers; the 24 MB limit is gone. The other computer needs this version too. Cloud chats still take files up to 20 MB each.
- In the sidebar, an Intern with nothing to do is asleep, so you can tell at a glance who is working. The line under its name also says when it needs you or is done.
- On GitHub, mention @zusehq or start a line with /zuse to hand Zuse an issue or pull request. @zuse still works, but it's someone else's account and may notify them.
- Comments on a chat's pull request reach it only from people who can write to the repository. Other people's used to wait for the next turn.
- Auto-fix acts only on reviews from your repository's team and the bots on your list. Anyone who reviewed a public pull request could send the chat back to work.
- An archived cloud chat with an Antigravity agent is backed up with what the agent remembers, so it goes on where it was when you open it again.
- Connecting a coding agent says when a token or key was refused or the check took too long. A plan that has used up its limit can be connected.
- Every legal page gives support@zuse.sh as the contact address, and so does the Linux package.

### Fixed

- With several connected accounts for one agent, such as two Claude subscriptions, you can switch an open cloud chat or an Intern to another one in the model picker, as in a chat on this computer. The chat keeps its history, and new threads the Intern starts follow. Before, every open chat stayed on the first account.
- "Include review bots" under Auto-fix works. The switch did nothing, and every bot was included.
- Changing what reaches a chat in Settings also applies to pull requests that are already linked, unless you changed that one yourself.
- On iPhone, built-in Tailscale connects as soon as it's ready instead of waiting out a failed first try, recovers when you return to the app or switch between Wi‑Fi and cellular, and no longer turns itself off after a failed start.
- A pasted token or key is shown as connected only once it has been tried. The window said so before.
- A cloud Intern shows as working while it or one of its threads runs, also when you haven't opened its chat.
- A new cloud chat that got no computer tries again by itself, up to three times, and a new message there tries again too. Before, it waited until you pressed Retry.
- In a team workspace, Import from T3 Code now names the connected computers it leaves out, such as WSL, and says to switch to your personal workspace to import from them. The dialog closes when you switch, so its list is never the other workspace's. The WSL settings say where its projects and chats are too.
- A connected computer on slow Wi-Fi no longer drops and reconnects every half minute while it's still answering.
- Small diagrams in chats and pull requests, and small pictures in Markdown files, no longer have a large empty space around them.

## 0.30.2 - 2026-12-27

### Changed

- In a team workspace, the app checks once a minute that you're still a member, instead of every few seconds. A connection that drops for less than a minute no longer stops running agents.
- The team settings read the workspace's members again only while they are on screen.

### Fixed

- When a new cloud computer stops answering while it starts, the chat gets another one after a minute and a half and your first message arrives. It used to wait ten minutes and then fail.
- Antigravity in a cloud chat says when its quota is used up or a request failed, and shows its background agents. A turn that stopped on an error used to look finished.

## 0.30.1 - 2026-12-27

### Added

- Pull requests can be stacked from Zuse: start one on top, restack when a lower one changes or merges, and merge the whole stack in order. “Merge when ready” queues pull requests to merge one by one, or uses GitHub's merge queue where the repository has it.
- The palette also finds chats by what was said in them. Choose a message to open its chat at that place. It covers chats on this computer and on connected ones, archived chats too.
- Usage adds up all your connected computers, on desktop and the web. Pick one from the menu, or compare them under Breakdown → Computers. Computers that are offline are left out and named.
- iPhone, iPad and Android have a Usage page. It adds up tokens and estimated cost from every connected computer for 7, 30 or 90 days, with the agents, models and projects behind them. Pick a computer to see it alone.
- Open another computer's localhost pages here. In a chat on a connected computer, click a localhost link, pick a running server in the Browser tab, or type its address. It opens in Zuse or your own browser, live reload included. The Browser tab also forwards any port to the one you choose. Both computers need this version.
- On iPhone and Android, remove any computer, also one that's only linked to your account, and merge an old entry of a computer into its current one.
- Settings → Storage: see how much disk space worktrees, archived files and chats take, on this or a connected computer. Remove the large files archived chats left behind, such as apps, installers and test results, or have that done 7 to 90 days after a chat is archived. The automatic removal is off until you choose it. Chats, their code and small files always stay.

### Changed

- A message you send while an agent waits on a question reaches it at once and closes the question.
- On the web, chats, panels, Interns and the sidebar look and work like the desktop app.
- On the web, lists, plans and Interns update the moment something changes instead of being asked for again every few seconds, and a page left open asks for nothing.
- The desktop app's setup checklist, Intern list and computer panel update when something changes instead of asking every few seconds.
- A computer connected to your account asks the cloud for work about twice a minute instead of once a second. Approved work still starts at once.

### Fixed

- A cloud Intern checks in on schedule while its chat is closed. In a workspace, its sleeping computer never woke for a check-in, so it only ran once you opened the chat.
- Pull request activity and Slack replies run with the chat's own access. A Full access chat no longer stops to ask for approval.
- Comments on a chat's pull request start a turn only when their author can write to the repository. Other people's comments wait for the next turn.
- Only bots on your bot list reach a chat. An empty list used to let every bot in, deploy notices included. A review bot's status comment no longer starts a turn.
- Mentioning Zuse on GitHub works when your organization membership is private. You now need write access to the repository.
- Naming a package like @zuse/ui in a GitHub comment no longer counts as asking Zuse for something.
- Saved turns no longer fill the disk. Each chat kept a full copy of its project for the "Latest turn" changes; now it keeps only what Git doesn't already have. Existing copies shrink in the background after you update, and deleting a chat frees its copy.
- Restoring an archived chat brings back its own files. Zuse reused worktree names, so the next chat archived under the same name could replace the first one's archive. Names of archived chats are no longer reused, and older archives are matched to their chats again after you update. Where that isn't certain, the chat stays archived instead of opening on another chat's files.
- Archiving a chat leaves out rebuildable folders such as `DerivedData` and `node_modules` inside `.context`. Archives you already have are trimmed once.
- On iPhone and Android, a computer that's both paired and linked to your account shows once, and goes through your account when its own address doesn't answer.
- Removing a computer from your account, or turning off remote access on it, takes it off the list on all your devices.
- A repository checked out on several computers shows once in the sidebar, matched by its remote URL, even when one of the clones is shallow.
- Steering a queued message in a long chat no longer throws the view to the top and back down.

## 0.30.0 - 2026-12-26

### Added

- Pick the model when you create an Intern.
- Zuse for Windows can run in WSL. Turn it on in Settings → Remote access, and agents, terminals and git for your WSL projects run inside Linux. If you only work there, turn on WSL only and nothing but the window runs on Windows.
- Claude Fable 5.2, Sonnet 5.6 and Sonnet 5.5.
- Settings → Git & pull requests: choose who commits are from, how branches are named and how pull requests open.
- In New project, pick a connected computer and create folders on it.
- Import from T3 Code: bring your projects and threads over from any of your connected computers, WSL included, in Settings → General. Settled, snoozed and archived threads stay that way, and T3 Code itself is not changed.

### Changed

- A message sent while an Intern is working reaches it at once instead of waiting for the end.
- The New Intern dialog is wider: who it is on the left, where and how it runs on the right.
- An Intern picks the model of each thread it starts, and exactly that model runs.
- The model picker lists the current Claude and GPT models. Older ones are off, and you can turn them on in Settings → Providers → Models. Chats already on one keep working.
- OpenCode hides Claude, GPT and other paid models unless you have an OpenCode subscription. You can turn them on in the same place.
- On the web, the Computers button above a cloud chat's message box is gone. A command for your own computer still asks there, and has Stop while it runs.
- On the web, your chats are there as soon as the page opens, a cloud chat shows its messages without waiting for its computer, and going back to a recent chat is instant.
- On the web, the sign-in page shows at once instead of a "Connecting to your environment" card, and panels show the shape of what is loading instead of a spinner.

### Fixed

- Chat lists and live updates no longer load every cloud computer's full settings from the database again and again, only what changed.
- A message to an Intern shows the moment you send it, and stays on screen while the Intern wakes.
- Interns no longer load again when you switch workspaces.
- Work you stopped stays stopped, and a stopped message stays in the chat with Retry.
- An Intern keeps its working line and Stop while its computer reconnects.
- The first New thread after a start in a cloud chat opens empty.
- Questions and cards stay in the order the agent wrote them.
- Pull requests in a GitHub stack can be merged from Zuse. If others below it are still open, Zuse names them instead of merging them too.
- Zuse no longer closes by itself on macOS and Linux when a background process ends at the wrong moment.
- The Files pane keeps following changes after a reconnect, and Refresh now always refreshes.
- On the web, an open cloud chat connects to its computer again, so replies, cost and files update while you watch.
- On the web, a cloud chat's model list no longer waits for its computer, and says so with Retry if it can't load.
- On the web, a chat no longer stays stuck when the connection drops while its computer wakes, and a reload no longer sends a finished account back to Connect GitHub.
- On the web, a cloud chat no longer shows a second, empty tab with the same name.
- Undo on an archived thread restores it even if a build tool writes to its worktree meanwhile, and a message sent before it is back waits instead of failing.
- New Intern and Settings stay on screen when the chat you came from is deleted.

## 0.29.4 - 2026-12-23

### Added

- Keyboard shortcuts to switch workspaces.
- Interns can use the plugins connected to their chat.

### Changed

- Switching workspaces is instant: lists show from a saved copy instead of loading again.
- Unsent drafts are kept on disk and survive a restart.
- Attachments go straight to the computer, or to storage while it is away.

### Fixed

- Image and file uploads no longer fail after switching workspaces, and upload errors say what went wrong.
- A message to an Intern is kept while its cloud computer sleeps or is still starting, and wakes it.
- Late replies for the previous workspace no longer show as errors after a switch.

## 0.29.3 - 2026-12-22

### Added

- Any member of your Slack workspace can message a team Intern, without linking an account first. Slack guests still cannot.
- Interns can post images and files to Slack. A Slack admin may need to reinstall Zuse in Slack to allow files.
- Interns can make their previews public or private.
- Every team gets workspaces.

### Changed

- Worker threads open beside the Intern that started them.
- Interns ask before sending an email or merging a pull request.
- On cloud computers, posting files, preview access, these approvals, the model retry and the worktree fix arrive with the next cloud computer update.

### Fixed

- Picking another model or access level mid-chat is never refused, even while the cloud computer is asleep.
- An Intern's question can be answered while its cloud computer sleeps, and Send next sends a queued message exactly once.
- A model that stops responding is retried once, then the chat says so and offers Retry.
- Two repositories with the same name no longer share one permanent Intern worktree.

## 0.29.2 - 2026-12-21

### Added

- Claude Opus 5.6 is in the model picker, with effort, context size and Fast Mode.

### Fixed

- Interns ask before risky actions such as pushing to main, follow your steering mid-turn, and keep their permanent worktrees.
- A queued message the server rejects shows why instead of hanging on "Sending…".

## 0.29.1 - 2026-12-21

### Added

- New Intern offers one-click starter templates.
- Interns can share a short handoff digest of shipped work and what the team has learned, and new team memory starts from your repository's guidance files.

### Changed

- Switching to a workspace you have opened before no longer waits for the server.
- A new Intern shows its name and a thinking line from the moment it opens, never a blank pane.

### Fixed

- Interns in team workspaces take your answers and messages. Their cloud computers now answer the app, like personal ones.
- A cloud Intern's model picker lists the same Cloud models as a cloud chat and never stays on "Checking available agents"; anything it cannot load offers Retry.
- A cloud computer stays connected through sign-in refreshes and brief connection drops. Retry and Refresh access reconnect it instead of leaving the chat stuck on "Cloud access ended".
- The Interns icon opens your Interns instead of New Intern while the list is still loading.
- The app no longer hangs while it reconnects to a paired computer.
- Deleting a workspace asks for the right confirmation, is limited to its owner and cleans up everything it created.

## 0.29.0 - 2026-12-21

### Added

- Zappers are now Interns. Your existing Interns, chats and Slack and Discord channels carry over, and older apps keep working.
- Interns share a team memory, so what one learns about your workspace the others know too.
- Group related threads together in the Activity sidebar, across projects and computers.
- Math in LaTeX renders in chats on desktop and the web.
- On iPhone and iPad, change reasoning with a slider next to the model, in new and open chats.
- On iPhone and iPad, swipe a model to favorite it; favorites from every agent are listed first.
- On iPhone and iPad, a Tailscale screen in Settings shows your tailnet status.
- Buy the Unlimited add-on in Billing on desktop and the web: open models like DeepSeek, Kimi, Qwen and GLM run without using credits.
- With Unlimited, those open models also work in chats on your own computers. Local chats never use credit models.
- Kimi K3.1 Pro and Inkling 2 Mini are available to Unlimited subscribers.
- Antigravity is installed on cloud computers.

### Changed

- Answering a question is one smooth move: the options you did not pick fold away and the card becomes your answer, without a border, rounded like the chat bubbles.
- A new Intern starts calmly with a thinking line instead of a starting banner, and its first reply eases in.
- Interns have new blob mascots: 26 characters and a new orange, the same in every app, Slack and Discord. Existing Interns keep their colour and get a matching new face.
- On desktop and the web, mascots change shape and expression with what the Intern is doing; choose flat or 3D characters in Appearance settings, separately on each device.
- Chats show the logo of the model's maker instead of the Zuse harness logo, on desktop, the web, iPhone and Android.
- The Zuse harness is faster: it edits with patches, streams over WebSockets, runs commands in an OS sandbox and narrates its progress.
- GitHub status refreshes with fewer requests, and you can sign in to the GitHub App locally.
- Remote desktops on cloud computers respond faster.
- On iPhone and iPad, new chats start with full access unless you pick another level, and Local or New worktree and permissions are buttons above the message box.

### Fixed

- An Intern starts the worker thread you ask for and never reports a thread that did not run.
- A cloud computer that is starting is never shown as refused, and messages sent to it are not held.
- Antigravity question options show their labels, and you can steer Antigravity mid-turn.
- Typing ? in an empty message box no longer opens keyboard shortcuts.
- Unlimited turns no longer fail when the model's streamed text and final text differ slightly.
- Prompt suggestions survive syncing a chat to another device.
- On iPhone and iPad, models on your own computers offer their reasoning levels, a level picked in an open chat is used by the next message, and computers show their own names instead of "Computer".

## 0.28.6 - 2026-12-19

### Added

- Zappers in Slack and Discord greet a channel when added, check in every hour and stay quiet when nothing changed; a cloud Zapper can follow several Slack channels and read and post in Discord.
- Tailscale is built in: reach your computers over your tailnet without the separate Tailscale app, and your own devices connect without an extra approval.
- After a turn, a suggested next prompt appears in the empty composer; press Tab to use it.
- Add your own inference endpoints, including Vercel Token Pass, OpenRouter and local servers.
- Cloud setup opens after you buy a plan, with a setup checklist in Settings; plan and workspace changes show without restarting.

### Changed

- Slack, Discord and GitHub connect from Plugins through their own app pages.
- Fork actions say where the fork goes: same or new worktree, same or new machine.

### Fixed

- A new Zapper's first answer is accepted right away instead of the question coming back.
- When cloud or plugins are briefly unreachable, Zuse says so and retries instead of asking you to set up again.
- A cloud Zapper on a sleeping computer takes your message at once and wakes the computer in the background.
- Plugins with large tool lists, such as PostHog, load again.
- Browser focus, Cmd+T and Cmd+W follow the panel you are in.
- Bare file:/// links in messages are clickable.

## 0.28.5 - 2026-12-19

### Fixed

- macOS downloads are available again; 0.28.4 was published for Linux and Windows only.

## 0.28.4 - 2026-12-18

### Changed

- Team workspaces without a plan work on members' own computers; a plan is needed only for cloud computers.

### Fixed

- A new cloud Zapper shows that it is starting while its computer comes up, instead of saying it is offline.
- An answered question stays in the chat as a small card with the question and your answer.
- Claude messages in cloud chats send again instead of failing with "model option invalid".

## 0.28.3 - 2026-12-18

### Added

- Open models covered by the Unlimited Models add-on are marked Unlimited in the model picker and run without using credits; every other model is marked Credits.

### Fixed

- Add in the repository picker adds the selected repositories, even when another row is highlighted.
- Cloud failures show their real reason next to the message, and the app logs where they happened.

## 0.28.2 - 2026-12-18

### Added

- An icon rail at the left switches between Threads, Zappers, Automations, Pull requests and Plugins. The list beside it shows one section at a time, one line per thread.
- Search in the Settings sidebar finds a setting and highlights it.
- Reconnect a plugin in place, and go back from Plugins and a plugin's page.
- Paid plans include a one-on-one setup call, bookable right after checkout.

### Changed

- A sleeping cloud computer starts waking when you type or open its models.
- Cloud projects checked out on another computer show once in the sidebar.

### Fixed

- Answering a question wakes a sleeping cloud computer.
- Charts and visuals stay where they appeared when a turn finishes.
- A cloud chat whose model list changed no longer refuses every message with "Computer lost this turn".
- Messages in a cloud Zapper's chat send again instead of failing with "The cloud action was not confirmed".
- Changing a cloud chat's model no longer fails with "Chat choices unavailable".
- A message sent while a cloud computer restarts is delivered once it is back.
- A sleeping Zapper shows its saved conversation after the app restarts.
- A Zapper's working threads show above the composer while they run, open in the side panel, and leave when done.

## 0.28.1 - 2026-12-18

### Added

- A Zapper's chat shows a "Created automation" row when it sets one up. Click it to open the automation on the Zapper's page.
- Pinned chats have their own section at the top of the sidebar when you use more than one computer.

### Changed

- Automations a Zapper creates are on right away.
- In Slack, a Zapper answers only thread replies meant for it, and shows mentions as names.
- Slack chats start faster, get a title, and show the Zapper's own name and picture while it works.
- Onboarding shows every plan in one row, with Back and "Keep using this computer" right under them. Repositories you pick during onboarding show up straight away.
- The Slack plugin is out of the plugin catalog for now. Zappers in Slack work as before.

### Fixed

- A new cloud Zapper no longer opens to an empty chat with a model picker that never loads. If its computer can't be reached at first, it shows offline with Retry and tries again on its own.
- Create on Cloud no longer says "Connect Claude or Codex" when your models are set up.
- Scheduled and event automations run on Cloud.

## 0.28.0 - 2026-12-17

The first stable release since 0.27.19. It includes every change from the 0.28.0 previews.

### Added

- Team workspaces. Invite people with a role, share chats to view or edit, and share one plan, model keys, plugins, secrets, skills and automations. Messages in a shared chat run as the person who sent them.
- Zappers, under Settings → Experimental. Run one on this computer or on Cloud, where the Zapper and each of its threads get their own computer. In a team workspace a Zapper is shared with the whole team. Zappers set up their own automations and remember context.
- Zappers in Slack. Connect Slack, mention @Zuse or a Zapper by name in a channel, and keep a task going by replying in its thread. Mention @zuse on a GitHub issue to start a cloud chat there.
- Use Zuse from a browser without installing the desktop app: sign up, set up a workspace and a computer, and start cloud chats on the web.
- Run nearly 200 models on Zuse credits from your plan's allowance, at provider prices, beside your own subscriptions.
- New Cloud plans in vCPU-hours: Cloud $20 includes 160, Max $50 includes 400, Max 2x $100 includes 800 and Max 4x $200 includes 1,600. Large computers are available on every plan. Current subscribers keep their allowance until renewal.
- Computers as environments: one chat list across your computers and a Run on picker in the composer. An offline computer's chats stay readable, and messages to it go out when it's back.
- Cloud previews: private live links to apps running on a cloud computer, and published sites and files that stay up after it sleeps.
- Use Zuse from other apps over MCP.
- Settings → Bedtime locks the desktop app every night at a time you choose.
- Settings → Pull requests sets branch naming, drafts, auto-fix and Zuse Review, which now ships inside the app.
- Switch workspaces on iPhone, iPad and Android.
- Attach any file type, choose Persistent (24h) reasoning when the model supports it, and bring in your chats from Pi.

### Changed

- Hand off to Cloud moves the same chat, and follow-ups and Steer messages reach a running cloud turn.
- Cloud computers update their runtime and agents in the background while you keep messaging. Server updates and short drops no longer show a Reconnecting banner.
- Local agents use this computer's own logins, whichever account or workspace you're signed into.
- Every workspace gets onboarding with a Get started checklist, a base computer and a setup chat.
- Agent questions use one card on the composer, with numbered options and Back next to Continue.
- The model picker is a compact list with real brand marks and an account rail.
- Zuse opens straight away, and the desktop uses less battery and does less background work.

### Fixed

- A cloud Zapper opens in the same view as a local one. It starts on its own with "Starting your Zapper…", its question cards stay up while you type, and its background agents panel and usage show.
- Cloud Zappers start their worker threads, read their replies and send them follow-ups. A Zapper waits for a worker's reply instead of taking an answered question as the end of its work.
- Deleting a Zapper closes its conversations everywhere. Deleted or archived chats end without a Reconnect banner.
- Model names stay the same through a chat, instead of switching to the model's raw id.
- A computer waiting for your answer goes to sleep as usual, keeps the question while it sleeps, and still installs its updates.
- Mentioning Zuse in Slack works on team computers. When a request can't run, the thread says why in plain words instead of "(rejected)", and no computer is left running.
- Team chats no longer reconnect over and over.
- A slow reply from a credit model is no longer cut off, and you're never charged for a reply that was interrupted.
- New cloud chats start faster, especially on credit models.
- When a ChatGPT sign-in stops working, Zuse renews it once. If that doesn't work, it says "Reconnect ChatGPT in Settings" instead of failing silently.
- A message that can't start shows an error with Retry, instead of looking like it's working forever.
- "Waiting for computer…" no longer shows under a failed run.
- Older and newer versions of the app and a cloud computer keep working together.

## 0.28.0-preview.11 - 2026-12-17

### Added

- Several Zappers can share one Slack channel. Mention one by name (`@Zuse Atlas check CI`) or by number (`@Zuse 2 check CI`). When it isn't clear which one you mean, Zuse lists the Zappers you can pick.
- Keep a Slack task going by replying in its thread, without mentioning Zuse. Zuse reacts with eyes while it works and a check mark when it's done, and you answer an agent's questions right in the thread.
- Slack settings show a Reconnect button when Slack needs updated permissions. Your channel settings stay as they are.
- A strip above a Zapper's composer shows its running threads. Click one to open it.
- Switch workspaces on iPhone, iPad and Android from the top left of Chats, or More → Workspace. Cloud chats, repositories and agents follow the workspace you pick, and your computers stay connected. Chats a teammate shared for viewing open read-only.

### Changed

- Zuse replies in Slack use Slack's own Markdown formatting.
- Cloud Zappers open in the same Zapper view as local ones: Overview, Work, Threads and Drive, with the "Message your Zapper…" composer.
- A cloud Zapper's threads show under the Zapper, never in Projects, and deleting the Zapper removes them.
- Zappers read the repository they work on. A cloud Zapper works in its computer's checkout, instead of saying it has no code.
- Zappers run on Approve for me. Routine work goes ahead, and they ask you only for serious actions, like sending an email or pushing to main.
- Zappers no longer ask you before using their own Zuse tools.
- Settings → Agent accounts shows one row per agent. A sign-in that never finished no longer shows up as an account.
- The setup chat opens with one clear next step.
- The Import chat and GitHub menus show loading placeholders and share one compact card.
- The Dither wallpaper keeps the picture's own colors.
- Switching models mid-chat shows a centered divider.
- The context usage card takes less room.
- The update download ring is readable.
- Large videos, audio and downloads from a remote computer stream, instead of stopping at 32 MiB.

### Fixed

- The app no longer quits when a cloud chat reconnects or you click Try again on a cloud computer.
- A cloud computer recovers on its own when agent work kills its runtime.
- Connect Slack works again, instead of failing with slack_oauth_origin_mismatch.
- After you finish connecting Slack in the browser, the confirmation shows without a refresh.
- Cloud chats that start on a subscription model keep the full model list, including Zuse credit models.
- Answering an agent's question in a cloud Zapper or cloud chat works.
- Cloud Zappers start their threads.
- A new cloud Zapper opens on its conversation, instead of an empty chat saying you no longer have access.
- A new cloud computer no longer asks for an update in its first seconds.
- A cloud chat no longer flickers between "Reconnecting" and "restored" after a server restart.
- The Get started checklist no longer blinks while the sidebar refreshes.
- A failed run says "Run failed" once.
- Zapper threads follow their Zapper's access policy, so a thread on its own cloud computer goes ahead with routine work instead of waiting for an approval.
- Deploys and short drops no longer show a Reconnecting banner. When the connection really is down, the banner says whether Zuse cloud or the computer can't be reached.
- Older and newer versions of the app and a cloud computer keep working together.

## 0.28.0-preview.10 - 2026-12-16

### Added

- Use Zuse from a browser without installing the desktop app. Sign up, create or join a workspace, pick a plan, connect GitHub and an AI subscription, build a base computer and start your first cloud chat on the web.
- Cloud projects in the web sidebar show the repository avatar, when each chat was last active, and buttons to start or archive a chat.
- The web app has settings for workspace members, billing, Slack, the base computer, AI subscriptions and environments, plus a setup checklist, a workspace switcher and a tour.
- Run Zappers on Cloud, share cloud chats and answer computer requests from the web app.
- Teammates link their GitHub account during onboarding.

### Changed

- Cloud Zappers start on an agent you've connected, instead of asking you to connect Claude. The New Zapper form picks up agents you connect while it's open.
- Agent sign-in opens in a clean dialog.

### Fixed

- Choosing Cloud in a new chat picks one of your connected Cloud models, instead of asking you to choose one before starting.
- A cloud chat that has started no longer says "Choose a Cloud model".
- The model list always includes Zuse credit models.
- Chat tabs show the model's own icon.
- Closed cloud chats show their model's icon in the sidebar.
- Native Grok models work, instead of failing with http_426.
- Replies are no longer partly hidden as [redacted].
- Cloud computers pick up updates in place again.
- Cloud chats reconnect on their own instead of asking you to Reconnect.
- Slack settings let you choose a repository and connect Slack, with a cleaner layout.
- Cloud agent sign-ins stay connected when their token refreshes, instead of showing "Signed out".
- A cloud computer no longer freezes while a Zapper is working.
- The download page always offers the installer, even when the release lookup fails.

## 0.28.0-preview.9 - 2026-12-16

### Added

- Each cloud Zapper runs on its own computer. Zapper computers stay out of your chat list, and deleting a Zapper releases its computer.
- Team Zappers: in a team workspace, a Zapper is shared with the whole team. Teammates can message it in Slack or the app, and it works as its owner, with the owner's GitHub access and AI accounts. Only the owner manages it, from the app.
- Credit models are billed from your plan's allowance, the same pool as machine time. Usage and Billing show "Machine time · Models" under one balance. Trials can use credit models within their allowance.
- New Cloud plans in vCPU-hours: Cloud $20 includes 160, Max $50 includes 400, Max 2x $100 includes 800 and Max 4x $200 includes 1,600. Large computers are available on every plan, and the trial includes 8 vCPU-hours. Current subscribers keep their allowance until renewal.
- Zappers set up their own automations and check in on their own.
- Zappers remember context on their own, and chats show who is speaking.
- Archive and restore team cloud chats.
- A Get started checklist, clearer repository setup, and a folder picker for new projects.
- Attach any file type in chats.
- Zuse credit models work in team workspaces and appear beside subscription models on cloud computers.

### Changed

- Reaching your plan's usage cap or a member limit now says so, instead of showing a sign-in error.
- Questions from an agent use the new design on desktop: a tray on the composer with numbered options, progress dots, and Back next to Continue.
- Approve for me works on the built-in harness. When an agent fails to start, workspace setup shows the failure.
- The model picker is a compact list with real brand marks.
- The Zuse mark is bigger in the app icon.
- Clicking any blank part of the composer focuses it.
- Text file previews use the same rounded header pills as image previews.
- Only the active pull request tab looks raised.
- Desktop rendering is faster and uses less battery.

### Fixed

- A new Zapper no longer freezes while it is being created.
- A Zapper on a cloud computer replies to its messages.
- Credit turns no longer fail on a computer that just started, and a provider refusal shows a clear message.
- Attached images stay when you change a new chat's computer.
- A sub-agent's opening message shows once.
- A deleted team chat reads as deleted instead of showing a sharing error.
- Image and file previews work on paired remote servers and cloud environments.
- Running reviews are no longer marked as interrupted.
- Open pull request tabs stay open when you switch to a remote computer's chat.
- A new chat's sidebar row stays centered after the first message.
- Cleaning up archived workspaces no longer stalls the app.
- Duplicate favorite models are gone.

## 0.28.0-preview.8 - 2026-12-14

### Added

- Run Zappers on Cloud from New Zapper → Run on → Cloud. Each worker gets its own computer. Enable Zappers in Settings → Experimental first.
- Connect Slack from Settings → Cloud → Slack in personal and team workspaces. Mention @Zuse in Slack to start a cloud chat, or link a chat to a Slack thread.
- Mention @zuse on a GitHub issue to start a cloud chat and get replies on the issue.
- See active Codex thread goals and their status above the desktop composer.
- Markdown file previews render HTML headings, centered text, images and badges.

### Changed

- Onboarding offers a Cloud plan or the option to stay on this computer, then helps eligible workspaces build a base computer and open a setup chat. A skippable tour shows you around.
- New Zappers greet you with suggested first steps and know their linked projects. Routine work needs fewer permission prompts.
- Zapper panels are simpler, saved logins and cards move into More, and replies have clearer spacing.
- Titlebar tabs fit their titles, with a limit for long names.
- New-chat landing text sits directly on the wallpaper and adjusts for readability. Update notices and toasts share the top-right corner.
- Composer hints point to @ files, / commands and sessions.
- Bedtime shows locked hours on a noon-to-noon timeline. Workspace controls, computer status lines and the account menu are more compact.

### Fixed

- Onboarding finds local agents after a workspace switch or connection, and moves on after repositories finish adding.
- Antigravity sign-in and saved-account detection work on Linux.
- Web chats keep following new messages after scrolling past the bottom and bouncing back.

## 0.28.0-preview.7 - 2026-12-13

### Added

- New workspaces get a setup checklist for projects, chats and connections.
- Ask an agent to create a plugin for a public API that uses an API key or needs no sign-in.
- Manage external app connections from desktop device settings.
- Choose Persistent (24h) reasoning when the selected model supports it.
- Experimental Zappers can collect website details privately, save them on this computer and ask you to confirm supported purchases.

### Changed

- Cloud computers prepare runtime and agent updates in the background while you keep messaging.
- Each workspace gets full-window onboarding. Switching workspaces returns you to a new chat and closes the previous workspace's panes.
- Workspace settings and invitations have clearer member controls, invite results and join screens.
- Find connected plugins and apps in the composer's @ menu.
- Agent update notifications return to a smaller card.
- Controls use solid icons and brighter primary buttons. Agent questions have simpler choices and use the regular composer for typed answers.
- File previews have floating controls, ZIP browsing and slide previews.
- Desktop Zappers have guided setup, quoted replies, reactions and clearer progress. Project automations can send updates to a Zapper.
- Desktop uses less background polling and redraw work, and pauses hidden pane streams.
- The cloud desktop has refreshed window controls, files and dock, with less streaming work when windows move.

### Fixed

- The model picker no longer stays on "Checking available agents" when cloud model discovery fails; unavailable lists offer Retry.
- Plugin connections request the permissions they need and show when you must reconnect to grant access.
- Switching computers keeps the selected repository. Folder browsing and cloning stay on the chosen computer.
- Earlier messages load in chats that initially show only recent history.
- Text stays readable over wallpapers, and cloud chat messages fade beneath the titlebar.
- Attachment thumbnails stay visible during reloads, and inline images open with zoom and pan controls.
- File previews load assets and media from the computer that owns them.
- Web chat exports warn about missing files and previews, and fold agent turns like the transcript.
- Dragging chats in the web sidebar shows where they will land and keeps the list steady.
- Web usage refresh recovers when the account changes during startup. The model picker no longer leaves a stray blurred rectangle.
- Completed model replies no longer appear failed just because the connection stays open or closes afterward.
- Review setup offers Retry, progress shows recent activity, and unresolved findings stay visible.
- Model discovery can find models from a newer managed agent installation.
- Windows updates use the installer for installed copies, and shutdown gives agents time to stop.

## 0.28.0-preview.6 - 2026-12-12

### Added

- Export a whole chat from the web app as Markdown, JSON, HTML, PDF or a zip.
- Add chat and Zapper links to Slack channels. The Cloud settings panel was hidden in this preview.
- Turn off the composer's runner game in Settings → General → Composer.

### Changed

- Follow-ups and Steer messages reach the running cloud turn, so you can change direction while the agent works.
- The model picker has an account rail, faster model lists and steadier browsing.
- Enable Zappers in Experimental settings. Their conversations bring decisions and live activity inline, with pixel faces that reflect their status.
- Agent questions appear in one aligned card, with clearer answer controls.
- The sidebar fits more chats, has a smaller usage card and clearer agent update notifications.
- Automations have a cleaner page and editor, with easier model, account and schedule selection.
- Local chat usage reflects updated model pricing.
- New cloud chats keep the composer and first message in place as the conversation opens.
- Workspace onboarding also appears once for existing users, with clearer repository access links. iPhone and iPad visitors get a direct App Store link.
- The web app has refreshed loading messages while agents work.
- Agent activity names the running step, and file edits show file icons and change counts. Subagent handoffs open their own conversations.

### Fixed

- Selecting an offline computer no longer freezes the app.
- Changing a new chat's destination resets its draft agent and model to a valid choice.
- Cloud send errors no longer repeat "Couldn't send".
- Plugin requests from cloud chats no longer fail with a database error.
- Zapper files and worker reports survive retries.
- Scrolling up a little no longer snaps the conversation back down, and the composer scrollbar stays hidden when the browser sets a minimum font size.
- On iOS, pull requests can still be read when the computer is offline.
- Phones connect to your computer again over Wi-Fi and Tailscale after switching to team workspaces.
- Agent update cards stay above the conversation, and cloud subagent chips open their conversations again.
- Subagent handoffs settle cleanly without a stray waiting indicator.
- Steering keeps running command chips up to date. Agent sessions recover more reliably from brief locks and stay ready for follow-ups.

## 0.28.0-preview.5 - 2026-12-12

### Added

- Use Zuse from other apps over MCP. Add your computer's `/mcp` URL in another app, sign in, and pick which projects it can reach, on this computer or your other ones.
- Pick which agent account a new cloud chat runs on from the model picker when you have more than one.
- Revyl cloud phones in the Simulator pane, paid with Zuse credit or your own key.
- A resolved question shows its question and answer in the transcript.
- Run nearly 200 models from the major model makers on your workspace's Zuse credits, at provider prices. Credit models carry a Credits tag with their price in the model picker. Enabled for selected workspaces first.

### Changed

- Every account works inside a workspace. Your first one is named during onboarding, you can invite people into any workspace, and switching workspace switches plugins, cloud agent accounts, GitHub, billing and chats. Agent logins on this computer stay as they are.
- Opening a computer that's offline stops at "Connecting…" after 20 seconds and offers Retry.
- Sidebar usage limits stay up to date without pressing Refresh.
- The sidebar keeps its place and returns to the selected chat.
- Files staged in the composer survive a reload.
- Connection banners expand when you tap them.
- Reasoning changes stay on the model you picked.
- Zappers keep every request and stop splitting one feature into many threads.

### Fixed

- Cloud chats no longer vanish from the sidebar with "Cloud access changed" every few minutes when you also have a team workspace.
- Cloud chats with images, and large files such as videos and PDFs, load instead of reconnecting every few seconds.
- Reconnecting Codex for cloud chats no longer hangs on "Getting a sign-in code", and a cloud login refresh that never reached the provider is retried.
- Failed turns pause the queue instead of skipping ahead, short provider outages are retried, and agents can read uploaded images after a restart.
- A sleeping cloud computer shows Sleeping with a Wake button instead of retrying every few seconds, and the sidebar keeps your saved cloud chats while it reconnects.
- The "Thread archived" toast stays open while you hover it.
- Automations pick the right cloud project.

## 0.28.0-preview.4 - 2026-12-11

### Added

- Bring in your chats from Pi, alongside the other agents' history.

### Changed

- Zuse opens straight away. Agent version checks run after the window is up instead of before it.
- Cloud computers stay awake while the agent has background work running, such as subagents or long commands, even when no turn is active.
- Local agents use this computer's own logins again, whichever Zuse account or workspace you're signed into. There are no ownership checks or Import button, and logins saved per account are carried over. If you connected ChatGPT or SuperGrok for the built-in agent on a preview build, reconnect it once.
- The settings computer picker sits in the page title row.
- The chat top bar no longer shows the Earlier chats clock or the computer name.

### Fixed

- Providers shows signed-in agents as signed in.
- Cloud computers on older runtimes update in place instead of staying pinned, and a stuck repair no longer blocks Restart.

## 0.28.0-preview.3 - 2026-12-10

### Changed

- Your other computers' chats open in this window the way cloud chats do. This computer's state always stays in charge, and sends, terminals and files go to the computer the chat runs on. New chats start on this computer unless Run on picks another one.
- Messages written while a computer is offline go out when it comes back, even after you leave the chat.
- Thread tabs, forks and handoffs finish on the computer they started from.

### Fixed

- A rejected message always shows its reason.

## 0.28.0-preview.2 - 2026-12-10

### Added

- Settings → Bedtime: lock the desktop app every night at a chosen time. A full-window lock screen covers Zuse until it opens again on its own in the morning, including after a restart. A passcode someone else sets is needed to unlock early (15 minutes, an hour or the rest of the night) and to change or turn off the schedule; repeated wrong guesses pause unlocking. A heads-up toast appears ten minutes before bedtime, and running agents keep working while locked. The lock screen keeps to the moon, the time and when Zuse opens, with the night's progress, any agents still working and the passcode unlock kept small at the bottom.
- Create a workspace from a small name dialog in the workspace switcher or settings, instead of a separate page. When team workspaces are turned off, Create workspace is hidden.

### Changed

- This window is the one place you control everything from. Your other computers show up in the sidebar as relayed sources, the way cloud chats do, and clicking one of their chats opens it here without switching your main computer.
- Agent logins already on this computer are picked up automatically when you sign in, so there's no Import button anymore.
- The workspace switcher folds into the sidebar footer as a small avatar. Its menu starts with who you're signed in as, keeps Create workspace with the workspace list, and puts settings and plan underneath. Without a team, the workspace is called Personal.
- On the Free plan, the sidebar shows a quiet Free badge instead of a green Upgrade button that looked like an app update. Clicking it still opens the upgrade flow.

### Fixed

- Selecting a chat no longer highlights two rows at once, and new chats start again.
- The providers page refreshes right after you sign in to an agent.
- A refused run shows as a failed turn with the reason.
- When storage drops a connection partway through an archived chat's backup, the upload now retries that chunk instead of starting over from the beginning.
- The workspace switcher fits in the sidebar footer again instead of getting cut off.
- Zappers, the SDK and `zuse-control` work again: since team workspaces the engine refused their calls with "Workspace changed".

## 0.28.0-preview.1 - 2026-12-10

### Added

- Team workspaces. Create or join one from the workspace switcher, and see invitations in the app. Members get a role (owner, admin, developer, member or billing), chats stay private until their creator shares them as View or Edit, and messages in a shared chat run as the person who sent them. The workspace shares one pool of hours, split by who sent each turn, and owners can set a monthly limit per member. Model keys, plugins, the machine recipe, secrets, skills, instructions and automations can be shared across the workspace.
- Computers as environments: one chat list across all your computers, and a Run on picker in the composer that defaults to the computer last used for the project. Another computer's chat opens in this window with its own tabs and side panels; nothing switches the whole app.
- An offline computer's chats stay readable. The composer keeps your draft and says the computer is offline; pressing Send holds the message until the computer is back, with Cancel.
- Cloud previews: private live preview links to apps running on a cloud computer, with wake, stop and sharing. Publish versioned sites and files that stay available after the computer sleeps, made public only when you choose. Agents can find previews, save startup commands, and publish or unpublish their outputs.
- Settings: one Settings for selector at the top of every page whose values live on a computer (Providers, Accounts, Plugins, Archived chats). All computers sends provider switches and update policies to every connected computer.
- Settings → Pull requests: branch prefix and naming, open as ready or draft, auto-fix and review bots, and Zuse Review options (review new PRs, which account and model, fix what it finds).
- Zuse Review ships inside the app, with nothing extra to install.
- Automations can run in a new worktree and on another connected computer or Cloud, pick a model from the agent's list, and keep one continuing session across runs.
- Pick another computer on the first step of adding a project.
- Sidebar rows show a hover card with the chat's full title, status, project, computer, branch, agent, model, pull request and last activity.
- The Changes view highlights the changed words inside changed lines.

### Changed

- Hand off to Cloud moves the same chat: the open tab and sidebar row carry on in Cloud, and the transcript shows a Moved to Cloud divider (Moved back to your device after a move back). A failed move says Couldn't move to Cloud with Retry, and the chat keeps working where it was.
- Faster cloud: compressed connections for Cloud, the web app and paired computers; unchanged lists and history come back from cache; and a cloud chat opens from cache in one round trip.
- The model picker gives each saved Claude account its own tab, labels groups with the account they list, and shows the account in the hover card. Rename accounts in Settings → Accounts.
- PR auto-fix stays on while a PR is a draft and starts once it's ready. Its switch and progress moved into the PR status card, and it can cover all of a chat's PRs.
- Archived chats keep their sleeping cloud computer for one day instead of seven, then back it up and delete it. Opening the chat again restores the computer from its backup.
- Toast actions such as Undo sit inline, and error toasts are roomier.
- The right sidebar's tabs fit their titles, long titles fade out, and PR tabs show only their number.
- On a phone, the composer is shorter, its toolbar shows only icons when narrow, and tray messages wrap instead of running under their buttons.
- The web sidebar scrolls as one region from the nav to the chat list.
- The bottom terminal reopens at once instead of replaying its output.

### Fixed

- A chat links every pull request it opens, including while its turn is still running.
- A cloud chat reconnects to its computer on its own after the Mac sleeps, instead of saying Sign in until the app restarts. Connection errors show their real reason, and a dropped cloud chat shows one offline notice instead of two.
- An archived chat's backup retries a failed upload instead of stopping after one attempt, and reports why it failed.
- Moving or pinning a chat into a section is saved right away.
- Sidebar rows and their actions (open, rename, pin, archive, delete, drag, snooze, sections) act on the row's own computer.
- Offline computers are named correctly in the sidebar, and sends on an offline computer's existing chat are held until it's back.
- The Settings for selector shows its All computers label, and a provider whose switch differs between computers shows Mixed.
- Moving a chat to Cloud no longer fails because the cloud computer hadn't finished cloning the repository.
- Cloud backups of archived computers retry dropped uploads instead of stopping after one attempt, and record why a backup failed.
- Archiving many cloud computers at once no longer slows the rest of the service.
- The Annotate popover no longer covers the composer and takes its click.
- Profile pictures show in the web app again.
- The web Pull requests page checks the owner/repository field again.

## 0.27.19 - 2026-12-08

### Added

- Hand off a local chat to Cloud from its environment card, and move it back. The move's progress shows on the card; once moved, the local chat reads Moved to Cloud with a dimmed composer and Move back.
- Pull requests: a Zuse Review section in the PR pane. The review runs on your device with your own agent subscription, its findings open at the flagged lines of the diff, and the finished review is posted by the Zuse GitHub App.
- Pull requests: a searchable PR picker, and linked PR counts.
- iPhone: chats hold several sessions as panes you swipe between, and follow-ups queue while a turn runs.
- iPhone: dictate messages with on-device speech recognition, open each subagent a turn starts to see what it did, and change a chat's model or agent mid-chat.

### Changed

- Hand off a chat mid-turn without stopping the rest of the computer. Only chats working in the same folder hold a handoff back, and the card names the one that does. A running turn stops as Stop would, its queued messages travel with the chat, and the agent continues on its own where it lands.
- The Pull Requests board and detail pane are tidier: compact controls, a grey status card, Activity inside Summary, a reviewers popover, number-only PR tabs and a purple merged state.
- The model picker's controls are refined, and you can rename the account labels in the sidebar.
- Lower memory and idle CPU, a faster first word from the agent, and quicker recovery after a crash.
- Archive failure notifications are compact.
- iPhone: typing, swiping and opening chats are smoother, replies are selectable, and every agent shows its own logo.
- Image builds wait for the network and retry on network errors, and a setup that failed on the network rebuilds on its own.

### Fixed

- Cloud chats keep working when another desktop on your account closes or a live feed drops. Only a definite change, such as signing out, removes a chat; dropped feeds reconnect without clearing it.
- The command palette no longer crashes across computer connections.
- Chat status, quota recovery and history loading are correct again.
- A cloud computer left in standby is no longer treated as asleep: its sleep finishes, and standby time raises a cost alert.

## 0.27.18 - 2026-12-07

### Added

- The PR pane opens on a status card: comments, reviews, checks and whether it can merge, one row each. What needs work has a Fix button that puts the repair on the chat's composer, ready to send. Merge, the section tabs and the pane's actions sit in a top bar, and the comment box ends the page.
- Sign in to an agent's provider right from the chat. When sign-in has expired, enter the code above the composer, or choose Use a code when the browser sign-in stalls; the message you were sending goes out once you're in.
- Visualize replies show their preview inline in the chat, in the app's fonts and colors, instead of a file path.
- The sidebar's usage limits list every provider you're signed in to.
- iPhone: delete your account from More → Account. It ends your subscription and removes your sign-in, cloud chats and cloud computers; projects and chats on your own computers stay.
- iPhone: Zuse asks before sharing what you write with the AI company behind your agent. Change your answer, or read the privacy policy, in More → Privacy.
- Web: a setting for what Enter does, with Auto to pick for touch keyboards.

### Changed

- A new icon set: Zuse's own solid icons across desktop and web. Compacting a chat's context shows as a divider with the size before and after.
- The computer menu is cleaner. Hand off, SSH and the folder apps open as side submenus, and Hand off lists your devices by name. Restart, Recreate and Delete ask in a proper dialog instead of inside the menu.
- While a computer is being updated, the menu, header and composer say Updating computer with the step it's on (backing up files, creating the new computer, restoring files) instead of Sleeping.
- Update computer moves the computer to the latest base, so Hand off works right after.
- Local projects use your system's folder picker, with its New Folder button.
- Remove your Google login in Accounts to switch to another one.
- The Zapper page has one top row, with the sidebar button and a single cost.
- The update progress percentage is smaller and centered.
- iPhone: New Chat is simpler. It shows where the chat runs and its repository, remembers them with the model and permissions, takes photos and files, and stays above the keyboard.
- iPhone: chats open on the conversation. What finished commands and edits ran and printed loads when you tap them, so more messages fit in the first load. Older messages load before you reach the top, messages you send appear at once, and pull requests are only looked up when you open them. Needs this version on the computer too.
- iPhone: a cloud chat's start shows inside the conversation.
- iPhone: messages fade out under the header and around the message box, all the way to the edges of the screen.
- Web: the Plugins, Pull requests and Zappers pages have a sidebar button, and phones get a session actions button in the sidebar.

### Fixed

- A cloud start that never comes online stops at its deadline, so the computer doesn't keep running, and Archive always works.
- Long cloud chats loaded from saved history no longer pile earlier messages at the bottom without their replies. Images in saved history say Connect to view and load once the computer is reachable.
- An offline computer keeps its cached chats on screen with a "Device offline" row and Retry, instead of an error page.
- Highlighting text to annotate it works in cloud chats, and Full Access stays on for a chat's later turns instead of asking again.
- Changing a cloud chat's permissions or model on iPhone no longer fails; the change goes with your next message.
- iPhone: chats with very long replies no longer freeze the app as you scroll back, or open on a blank screen.
- iPhone: the keyboard no longer covers the end of the latest reply.
- Web: terminal text is no longer squashed, and controls that only show on hover appear on touch screens.

## 0.27.17 - 2026-12-06

### Added

- Hand off a cloud chat to one of your devices. Choose Hand off in the chat's computer menu, then pick this computer or another connected Mac or Linux machine. The chat moves with its whole history and its uncommitted code: staged, unstaged and new files. The code lands in `~/zuse/cloud/handoff/<owner>-<repo>/<chat>`, as a worktree of your own clone when one is open, or a fresh clone. The cloud computer pauses, and its menu then reads "Moved to <device>". Nothing is pushed to GitHub. If the same agent runs on the device, it picks up its session where it left off; if not, the next turn starts from the transcript. The agent is told what moved on its next turn. The menu shows each step, and a computer that's too old to hand off offers Update computer.
- Cloud agents can share out work. A cloud agent can start other chats or separate computers, hand them parts of a task to run in parallel, pick which agent and model they use, message them, answer one that's waiting, and read back their results.
- Annotate chat text: highlight a passage, add a short note, and the quote and note go into the composer's tray to send with your next message. Works on desktop and in the browser.
- The PR pane's Summary shows the pull request's stack, and its text renders GitHub alerts, collapsible sections, checklists, bot icons and GIFs. Summary and Activity have a comment box with teammate @mentions.
- Visuals can show screenshots and images as they are.
- Web: the hosted app opens on a short setup (Cloud or your own computer, sign-in, plan, GitHub, repositories, agents, and Configure with an agent), then works like the desktop app, with cloud chats in the sidebar.

### Changed

- Cloud chat files upload as soon as you attach them, so Send only has the message left. Removing a file stops its upload and deletes what already landed.
- Activity is one list across all your computers and includes cloud chats; the computer switcher under it is gone. Archive, pin, snooze, settle, reopen and draft clear can be undone for five seconds with Undo or ⌘Z/Ctrl+Z. Snooze offers one hour, tomorrow or a custom time.
- Zappers from every computer are in one sidebar list with one "+" button. Creating a Zapper asks which computer it runs on when more than one can.
- The PR pane is tidier: comments and diff files sit on quiet cards, review threads nest under their review, Summary is more compact, and the diff shows one line-number column. Merge can go through when GitHub hasn't decided yet, with an optional comment posted after it's accepted, and auto-merge and force merge each get their own list of methods.
- Cloud chats are named from the first line of your message that has words, instead of falling back to the branch name when the message starts with a blank line.
- A short chat stays at the top of the window instead of sinking to the composer, and the Activity sidebar has tighter spacing.
- Quitting the desktop app no longer pauses for several seconds.
- The composer no longer shows the "20 max" attachment label.

### Fixed

- A message the cloud computer lost no longer blocks Send. It stays in the chat with its files and "Didn't go through", with Retry and Dismiss, and your new message goes out. Files uploaded for an older cloud computer that can't read them wait for Update computer instead of being lost.
- Pull requests load in the PR pane, the Pull requests board and PR cards when the chat's cloud computer is asleep or the chat's device is offline, read through this computer instead.
- `git push` and `gh` keep working on cloud computers that have been running for a long time. When the computer can't sign in to GitHub, git and gh say why and what to do.
- Wake in the cloud computer menu wakes the computer: the menu shows "Waking…" and the chat connects, instead of staying on "Sleeping". A Wake pressed while the computer is going to sleep runs once it's asleep.
- A cloud computer woken by a message shows as running and its reply appears, even without a live connection.
- Copying selected chat text with ⌘C works again on desktop, and browser selections no longer disappear while a reply streams or the chat scrolls.
- HTML files outside the project on a cloud computer or another device, such as `/tmp/review.html`, open as a rendered page instead of source.
- Long highlighted code blocks wrap again when Fit content is on.
- An asleep cloud chat's visual shows a tile that wakes the computer, and the visual loads once it's up.
- iPhone: chats open on their latest messages and load older ones as you scroll, so large chats open much faster. The chat list updates by itself, and sending no longer waits for it.
- iPhone: long chats no longer open on a blank screen, and "Show earlier" keeps your place.
- iPhone: a computer paired over both Wi-Fi and Tailscale keeps both routes and lists them under Ways to connect. Changing networks reconnects right away.
- Web: the right panel keeps the width you dragged it to while you type and when it reopens.
- Web: on a phone, the app shrinks to fit above the on-screen keyboard so the prompt box stays visible.

## 0.27.16 - 2026-12-05

### Added

- Cloud attachments upload straight to storage, many parts and files at once, instead of one piece at a time through the server. Eight Mac screenshots reach the cloud computer in about 4 seconds instead of about 20.
- A cloud message takes up to 20 files and 200 MB together, up from 8 files. The attachment strip shows "20 max", and files past the limit are left out with a note instead of a red error after Send. New cloud computers still take 8 files on the first message for now.
- PDF previews in desktop and web Files panes, including documents on connected and cloud computers. Read pages with Previous and Next, zoom in the desktop viewer, and retry a failed preview without relying on an installed browser PDF plugin.
- Download files from cloud and connected computers to this computer from the Files pane. Desktop opens a local Save dialog; web uses the browser download manager, with progress, cancellation and retry. Transfers currently support files up to 32 MiB.

### Changed

- Large images are shrunk before a cloud upload to the size models read, and screenshots without transparency go as JPEG when that at least halves them. Images shrink side by side, off the main thread.
- A message its cloud computer refused goes back into your draft with its text and every file, instead of staying as a dimmed bubble. The tray above the composer says why, offers Discard, and offers Split when the files are too large together; files over the limit are outlined and Send waits until the draft fits.
- With Cloud selected, the model picker shows only Cloud's providers, not this computer's saved accounts, and a cloud send carries only the options Cloud offers for that model.
- Cloud machine sizes open in their own submenu beside the Cloud row, with each size's resources on its own line.
- The update card's release notes are easier to scan: bullets, four highlights with a count of the rest, and entries that stay inside the card. The What's new dialog is more compact, with the title first and the version and date beside it.
- Tab titles get more room: the close button appears on hover without shifting the tab, and unsaved dots stay visible.
- Zapper Overviews list Needs you first in a section of their own, fold each section from its header, and show only live threads. Zapper thread rows read `CODE · issue title` with one status mark, in the same colours on the sidebar, panel and Overview.
- Computer tasks show a computer icon and the computer's name, and the duplicate "Running on…" panel above the composer is gone; the composer's Stop cancels running computer commands.

### Fixed

- A cloud file over 20 MB is refused before it uploads, a retried upload sends only the parts that didn't finish, and an upload whose links storage refuses gets fresh links instead of failing.
- Cloud chats left open over sleep no longer show finished steps as running for hours. They follow saved history while the computer connection is down, and reconnects start again as soon as the Mac wakes or its network changes.
- Picking a model on this computer and then switching to Cloud no longer fails the first send with `cloud_task_model_option_invalid`.
- Opening Files, Terminal or another sidebar tool on a sleeping cloud computer wakes it and opens the tool once it's ready.
- Cloud tabs show the current model's icon after you switch models.
- Archived cloud chats no longer come back in the sidebar when another connected computer still has them cached.
- Switching computers keeps the sidebar steady, shows each computer's Zappers, and counts every working chat. Cloud PR controls follow the conversation on screen instead of reporting a live chat as missing.
- After a CLI update, Zuse picks up the new executable instead of an older install, and a failed update check shows the installer's output and the path it checked.
- Prepare handoff carries tool results, keeps intent-to-add files tracked, and explains each refusal, naming the file when there is one. Chats with attachments are refused instead of exported without their files.
- Web: approving a permission request ("Allow once", "Always allow…") reaches the agent instead of being read as a denial.
- Web: wide code blocks inside lists, quotes and long highlighted blocks scroll sideways.

## 0.27.15 - 2026-12-03

### Added

- Snooze and Settle for chats, Zappers and cloud workspaces. Snooze hides one until a time you pick, and a new question, approval or failure brings it back early. Settle parks it until you reopen it. Undo, search and the context menu always bring it back.
- An optional Activity sidebar, turned on from the sidebar's View options: Pinned and Active chats sit above Working, Snoozed and Settled shelves, and running chats move into Working by themselves. The Standard sidebar stays the default, with Zappers in their usual place.
- CLIProxyAPI is one of Claude Code's ways to run: if you run one, it shows under Claude Code in the model picker, after your saved accounts, and gets its own place under Claude Code in Settings → Providers (address, status, Check, Edit, Forget, On/Off). A chat runs on exactly one of the device login, a saved account or the proxy, and a proxy chat that can't reach its proxy fails instead of quietly running on your account. The web client has the same entry, settings and errors.
- A cloud turn that failed for a known reason gets a row naming it, for example "Model at capacity", with Retry and Dismiss. Retry resends the same text, files and settings.
- Prepare handoff in the conversation summary menu packages a local chat's history, commits and uncommitted changes as a checkpoint for moving it to another machine. Moving the checkpoint isn't available yet.

### Changed

- A message is never refused because of what the cloud computer is doing. While it's setting up, restarting, going to sleep or recovering from a failed wake, the message waits and is sent once the computer is ready.
- A cloud turn that makes no progress for 20 minutes ends as stalled instead of showing as running for hours, and the messages queued behind it move on.
- Queued messages say why they're waiting: "Waiting: sends when the computer wakes" or "Waiting: retry or discard the earlier message".
- When Cloud refuses an action, the desktop says why (machine minutes used up, plan ended, a billing problem, credit used up, the chat's account not available, GitHub account changed, repository no longer reachable) instead of "no access". A send refused for billing offers Open Billing next to Retry and Edit.
- A repository setup that can't reach GitHub says "Couldn't reach GitHub from the cloud computer" instead of asking you to check GitHub access. Retry restarts setup on the same computer and the waiting message is sent once it finishes. Archive works while a computer is still setting up.
- Each saved Claude Code or Codex account gets its own tab in the model picker, with a letter badge and the email in its tooltip, instead of numbered model names like "Opus 5.5 · 1".
- A chat's cost covers the whole thread, including closed tabs and subagents, and its tabs share open panels and review state. Separate chats keep their own layouts.
- Remote browser access opens the same sidebar, conversation tabs, settings and pages as the desktop app.

### Fixed

- Cloud chats keep the model you switched to when you reopen them or come back to them.
- Chat visuals load in local, remote and cloud chats. A cloud chat's visuals load once the computer wakes, failed reads retry by themselves, and "Visual unavailable" offers Retry.
- A billing refusal no longer deletes a cloud chat's saved history or clears the sidebar's cloud chats; only lost access does.
- The model picker shows one recovery note at a time, Tab reaches its Retry and Settings buttons, and Retry keeps focus in the picker.
- Forgetting CLIProxyAPI can't be undone by a save that started earlier, and a model switch made on another device wins over an older pick on this one.
- The cost bar keeps its last model's segment visible.
- Reopening a cloud chat moves its open file tabs to the reopened chat instead of leaving them waiting for a connection that never comes.
- Pairing a device with a Windows computer no longer fails with "Pairing authority is closed".

## 0.27.14 - 2026-12-01

### Added

- The PR view shows which review feedback is resolved. Feedback counts unresolved and resolved threads, and each comment is marked Resolved, Unresolved or Outdated. Unresolved comments open with the full text and the diff lines they're on; resolved ones start folded into one row. Any card can be opened or closed.
- Picking another computer in the composer carries what you typed into that computer's new chat, below anything already drafted there. Attachments and chips stay with their own computer, and the move is one undo step.
- When a model says it's at capacity, the chat retries up to three times a minute apart and shows that it's waiting. Stop cancels the wait.
- Cloud projects show their GitHub owner's avatar in the sidebar instead of a "HO" monogram.
- Settings → Remote access lists your saved computers, shows which are offline, and lets you remove one. Remove waits while that computer still has unsent work, such as a draft, a pending send or unsaved files, and says what's holding it.

### Changed

- Cloud Desktop has a refreshed dark look with a dock and workspace bar, and scrolling and redraws stream with fewer stalls. New cloud images include it.
- Cloud usage names chats by their title instead of their branch, with "Untitled chat" when there is none.
- The chat cost popover counts today's cloud machine minutes as a labelled estimate until billing settles them, instead of showing 0.
- Clicking a cloud chat in the sidebar reopens the tab you last had open in it.
- When a computer goes offline, the open chat stays on screen from the local copy with an offline notice above the composer, instead of a full-page retry screen.
- Desktop is offered only in cloud chats.
- Connected computers always show in the new-chat computer picker, even without a checkout of the current project.
- Long conversations handed to a fresh session send a bounded summary of the history; the agent can still read older messages when it needs them.
- Connected plugin calls that fail in the cloud say why (bad input, sign-in, tool policy or the call itself) instead of a generic rejection.
- Empty cloud projects no longer get a sidebar heading.
- Sign-in and integration pages in the browser now show an animated Zapper mascot that smiles when it worked and looks worried when it didn't, following your pointer. Every callback page drops the dithered background for a plain one.

### Fixed

- The chat cost popover's bar shows every model's share; a chat that used two models no longer shows only one.
- Connecting a computer no longer hides Zappers and the sidebar view and order controls, resets your view and filter, or shows projects without chats.
- Dragging a chat in the sidebar and releasing it outside a drop target no longer leaves a blank slot.
- The model picker keeps the account you chose for a chat after accounts load, and starring a model keeps the hovered account.
- Tailscale shows as connected when Zuse is opened from Finder on macOS.
- Devin Fusion's lead and sidekick choices are readable in the model detail card: long option lists open as a list you can actually read instead of squeezing into one row of segments truncated to dots.
- Racing command drains can no longer apply an input answer twice and then mark the successful answer as rejected.
- New worktrees start from the freshly fetched remote default branch instead of the project folder's current branch. Failed fetches stop creation, and retries keep the worktree requirement across restarts so later messages cannot run in the original checkout.
- A chat's Files tab stays open when you switch away and come back (for example between cloud chats). Before, the pane could fall back to its launcher with no Files entry, leaving no way back to the tree.

## 0.27.13 - 2026-11-30

### Added

- Desktop for cloud computers: watch and control your cloud computer's screen from the right sidebar (+ → Desktop). New cloud computers come with it; existing ones show "Desktop isn't on this computer yet" until they move to the new image.
- Plan mode ends with a "Plan ready" bar for Codex and Claude chats. Approve (⌘/Ctrl+Enter) turns plan mode off and asks the agent to implement the plan; Keep planning (Escape) keeps plan mode on so you can give feedback.
- Choose a saved Codex or Claude account per chat. Accounts show as separate tabs in the model picker, each chat keeps its choice, and two accounts can run at the same time.

### Changed

- The Desktop switch moved from Settings → General to Settings → Cloud computer → Overview. If you turned it on before, it stays on.
- The Desktop pane shows clear states: asleep (with Wake computer), waking, connecting, not on this computer yet, and couldn't open (with the reason and Try again).
- Projects shared across your computers show once in the sidebar, with one combined chat list and an icon for where each chat runs: this computer, another computer or the cloud. The bottom computer switcher is gone.
- The PR view links a chat's own pull request automatically when the PR's branch is the chat's branch. Its settings live in a menu behind a gear instead of spilling over the header, and the "Link to this chat" chip is gone.

### Fixed

- A plan-mode Claude chat no longer refuses to leave plan mode with "Turn plan mode off before allowing this action"; the plan shows in the chat above the Plan ready bar.
- Hovering a chat that runs on another computer no longer says "this computer".

## 0.27.12 - 2026-11-29

### Added

- See what cloud agents cost. A cost pill in the top bar shows the spend on this machine by chat or model, and the Usage page has a Cloud view with cost by chat, machine, model and Zapper, plus machine time. Zapper threads show each worker's cost.
- Remote access over Tailscale. The Tailscale row in Settings says what to do next (get, open, sign in, approve), HTTPS turns on with the tailnet, and "Open in a browser" shows the `ts.net` address. Settings lists other Zuse computers on your tailnet with Connect.
- A computer on your tailnet can ask to connect without a code. Nothing is allowed automatically: each request shows a card with Allow / Deny, the asker's Tailscale account and a code to compare, and a row in Settings → Devices.

### Changed

- Setup chats keep one draft that the agent updates as it tests. A floating bar above the composer shows "Machine changes ready" with Discard and Rebuild, and each change in the chat is a compact "Draft updated" row you can expand.
- After Rebuild, a live build card shows each step with its time. A failed build names the step, shows the log and offers Ask agent to fix; your previous image keeps serving new chats.
- The build status updates live without restarting the app.
- Setup chats carry a quiet gear mark in the sidebar, and drafts, the bar and the build card open Settings → Machine.
- Pairing links carry every direct address, so one link or QR code works on Wi-Fi at home and over Tailscale away. "Copy Zuse link" in the Computer tab opens the invitation in Zuse. Apps from before this release can't read links with extra addresses.
- The working line in chats rotates through anime loading phrases, and running commands shimmer more visibly.

### Fixed

- A queued message no longer fails with "Couldn't send" when your agent, model and reasoning are unchanged. If it has to wait, a quiet "Sends after this turn" note shows instead.
- A running command stays "Running command…" while the agent narrates around it.
- An image build whose setup script leaves an agent folder writable by others fails with a plain sentence saying which folder, instead of breaking chats on the new image.

## 0.27.11 - 2026-11-29

### Added

- Configure your cloud machine image with an agent: Settings → Machine → Configure with an agent opens a setup chat where the agent tests a setup script and proposes changes to it and to your repositories. Review the change in the chat, then Apply & rebuild or Discard; computers keep the previous image until the new one is verified.
- Link pull requests to chats. The chat that opens a pull request or pushes to its branch owns it, you can link or unlink one from the pull request view, and reviews, checks and comments reach the chat as soon as they happen.
- A Skills page next to Plugins to browse skills from GitHub, preview their files and install them into a project.
- After a usage limit, a chat offers Resume now and optional Auto-resume at the reset time, with a default in Settings → General.
- Each Zapper keeps editable rules and notes files, and Drive shows a Zapper's files as a folder tree.
- Private secrets can be handed to an approved program or script, not only to a single web request; the approval shows exactly what runs and how it gets the value.
- More models with your own API key in the Zuse agent.

### Changed

- Syncing a cloud chat puts its files in a folder of its own instead of switching your checkout. The computer menu opens that folder in a detected app or copies its path, and an interrupted sync resumes where it stopped.
- Plugins are shared by local and cloud chats, so a plugin connected on the Plugins page works in every chat. Plugins connected before this release show once in a Reconnect list, and an agent can ask you to reconnect a plugin whose access stopped working.
- Sidebar lists show their first threads with Show more / Show less in place of the Settled section, a "…" menu on each thread (Share, Open in new tab, Rename, Move to archive, Delete), cloud threads can be renamed, and finished threads carry a status mark.
- Sidebar rows and tabs show a quieter loader while a chat still has background work running after its turn, and read as done once it ends.
- Composer notices open to their full text when clicked, and a failed turn shows as one quiet line with Copy instead of a red card. A chat stopped by an expired sign-in continues by itself once you sign back in.
- Issues read as one conversation shared by the Zapper and its threads, and an answer to a thread goes straight to that thread.
- The transcript's agent activity names the step running now again, read, edit and write rows show the file in a pill with its icon and line counts, and thoughts show a brain icon.
- Zapper characters keep their pixel art, and their faces show whether the Zapper is idle, working, needs you, failed, done, paused or offline.
- Keyboard shortcuts and other settings pages share one layout, and sidebar highlights line up with project headings.

### Fixed

- A cloud chat shows Stop and a sidebar spinner for as long as its turn is running, not only until its first reply segment ends.
- Cloud turns cut off when their computer renewed its credential recover instead of staying on "Starting agent turn…", and messages that cannot reach the server wait for the connection, then show "Not sent — Retry".
- A cloud chat's computer tools reconnect quietly after a dropped connection; the strip only appears when the problem lasts, and its Reconnect button works.
- Sending files in a cloud chat no longer stalls on a slow computer connection, and later messages no longer wait behind it.
- Subagents in cloud chats open in the right pane, and plugin card buttons such as Manage work in cloud chats.
- The agent-updates card draws above the conversation instead of underneath it.
- Image size notes from the agent no longer show as user messages in a subagent's conversation.
- Copy from the Edit menu copies selected chat text.
- Pasted cloud setup tokens with spaces or line breaks are accepted.
- Shortened links in the composer and sent messages no longer add a space before the punctuation after them.

## 0.27.10 - 2026-11-27

### Added

- Cloud chats can run commands on your own computers. The computer you are typing on is used by default, another one only when the agent names it, and every command asks you first in place of the composer (Allow once, for this chat, or always). The agent waits for the result and continues in the same turn; requests appear instantly and output streams as the command runs. Manage computers in Settings → Cloud computer → Your computers.
- Sync a cloud chat's files into your own local checkout: your branch and changes are saved first and restored when you turn it off, edits on your Mac pause sync instead of being overwritten, and commands on your Mac start in that folder.
- Expandable agent activity in the transcript ("Working for…" / "Worked for…") and issue, PR, conversation and subagent references shown as status chips.
- Steer an agent's sidekicks mid-turn and see them as subagents; open subagents from the web app.
- A Cloud / Tokens toggle on the Usage page, and a redesigned release dialog with full release notes.

### Changed

- Easier-to-read chats with softer contrast and clearer spacing, and a green glyph loader with rotating status text.
- Sidebar threads are two-line cards with project or branch, PR state, diff size and where the thread runs, plus a Settled section.
- New chats open on the project you choose from the sidebar, and New thread remembers your last pick (Local, Worktree or Cloud) across restarts.
- The model detail card opens on the right when it fits; newly opened files appear first among file tabs; cloud chat tabs show your first message until the title arrives.

### Fixed

- Claude models in cloud chats show the reasoning slider and 1M context again when a chat starts from a sidebar project.
- A sent message leaves the cloud queue exactly once instead of lingering there.
- File and image tabs on a running cloud computer load immediately instead of waiting on a wake.
- HTML files from cloud chats preview from the cloud computer.
- The new chat page keeps your unsent draft when you switch chats and come back.

## 0.27.9 - 2026-11-25

### Added

- Watch a cloud computer's desktop live with the new Monitor view.

### Changed

- The start screen fills the main area edge to edge, and tabs only appear inside a chat.
- Connected computers share one sidebar section.
- New cloud chats with attachments start their computer right away; files upload alongside with progress, automatic retries, and Retry or Remove if they fail.

### Fixed

- When Codex loses its connection to the model and retries, the chat shows a quiet "Reconnecting to the model… 2/5" status instead of a stack of red errors, and it clears once Codex is streaming again. If the retries run out, the turn ends with one error and a Retry.
- A Codex turn that goes silent for 15 minutes with no command or question open now ends with "Codex stopped responding" and a Retry instead of showing "working" forever.
- An open cloud chat whose connection silently dropped (after sleep or a network change) now reconnects and catches up instead of freezing partway.
- Files on a message waiting for its cloud computer upload correctly even when they are larger than about 0.5 MB, with Retry or Remove if the upload fails.

## 0.27.8 - 2026-11-24

### Fixed

- Each cloud chat keeps its own tab bar: switching chats shows only that chat's conversations, and no stray "New chat" tab follows you around. New thread opens a clean new chat (a new computer) instead of a tab; the tab bar's plus still opens a conversation on the same computer.
- The cloud tab bar's plus and close icons are visible again.
- Image links show their photo icon and normal link style again. In a cloud chat whose computer is asleep, clicking an image or file link opens a tab right away, wakes the computer and shows the file, with Retry if it fails.
- The Diff/Edit switch only appears for changed files git can compare, not for images, untracked files or unchanged files.

## 0.27.7 - 2026-11-23

### Added

- The plus button in a cloud chat opens a new conversation on the same cloud computer, sharing its folder, branch and files. The tab opens instantly; a sleeping computer wakes on the first message. The history button reopens the computer's other conversations.
- Sign up and start cloud chats entirely in the browser, with the web workspace closer to the desktop app.

### Changed

- Cleaner model picker: a provider rail with search, one-line rows, and a compact card with a rounded reasoning slider, icon toggles for fast mode, favorite and default, and a 200K | 1M switch shown only for models that support it.

### Fixed

- File and image links in cloud chats open from the cloud computer: images in the image viewer, other files in the file preview, with a short notice when the file is missing or the computer is offline.
- Files opened from a cloud chat appear as a tab beside the chat instead of replacing it.
- The sidebar keeps showing working and finished status for chats in the background, not just the open one.
- Missing plugin logos load on demand.
- Agent update failures explain what happened in one sentence; busy and offline installs retry quietly first.

## 0.27.6 - 2026-11-22

### Added

- Model picker with a provider rail, search, favorites and a hover card per model: set reasoning with a slider, fast mode and other options, add to favorites, or make it the default.

### Changed

- One composer chip shows the model and its reasoning level; the separate reasoning menu is gone.
- The access picker is a single icon with a short three-level menu; saved permission rules open with `/permissions`.
- Zapper chats open PRs, diffs and subagents as Zapper panel tabs, Threads lists show working threads first, and your own messages in a Zapper chat read as normal messages.

## 0.27.5 - 2026-11-22

### Changed

- Settings → Usage shows cloud compute only and appears for Cloud subscribers; local agent usage stays in the sidebar footer and its Full usage view.

## 0.27.4 - 2026-11-22

### Added

- Appearance: themes, an Add theme dialog and animated wallpapers.
- Zappers: soft pixel avatars that react (or your own picture), a PR tab with Merge, Open on GitHub and the missing PR facts, and a visible archive button.
- A background work row in the tray for running subagents and tasks.

### Changed

- Cloud is chosen in one place, the computer picker: one "This computer" row, the cloud size inline on the Cloud row, and the Worktree/Local chip only for chats on this computer.
- The first message of a new cloud chat pins to the top like any send and stays there when the computer starts and the reply arrives.
- Cloud chats show a working spinner on their tab and sidebar row; the cloud icon is green only while the computer is up.
- Settings navigation is reordered and the account card matches the other cards.

### Fixed

- New cloud chats appear in the sidebar right away and stay there.
- The Queued panel lists every queued cloud message and drops only the ones the agent picked up.
- Cloud usage loads for accounts with image builds.
- Usage settings page scrolling and chart tooltip.

## 0.27.3 - 2026-11-20

### Added

- Zappers: a cleaner New Zapper screen with a searchable repository picker, a first-run interview that writes the Zapper's own versioned INSTRUCTIONS.md, closable issue and document tabs, compact "Sent from Zapper" turns with a Zapper icon on its tool calls, and subagent chips that open in the side pane.
- In-app What's new.
- Remote access appears in every build.

### Changed

- New cloud chats show your first message instantly, at the top like any message, with the agent's icon on the tab and a sidebar row right away; it becomes one bubble when the computer's copy arrives.
- A cloud chat that is still starting belongs to its own tab: other tabs, new chats and the model picker keep working. Closing that tab shuts down any computer it started.
- Local and cloud projects link by GitHub repository; projects with the same name show as owner/repo, and a linked repository is a single row in the project picker.
- User chat messages render as Markdown.
- Zapper "Needs you" lists only real asks, Zapper-started threads stay out of the project chat list, and Zapper briefs are shorter.

### Fixed

- Cloud chats no longer show a stale "Waiting for computer…" or "Agent working…" after the computer is ready or the turn ends.
- A failed cloud start shows the server's reason with Retry and Delete, and Delete keeps your message; refused messages name the real reason instead of "busy".
- One unreadable cloud chat no longer hides the whole cloud chat list in the sidebar.
- Antigravity account removal, current ACP releases, and Zapper commands that kept failing.

## 0.27.2 - 2026-11-20

### Added

- Cloud first run: your cloud image builds by itself once repositories are connected (no setup script needed) and rebuilds when repositories change, with one progress row in Setup, First chat and Overview.
- The workspace menu offers Worktree, Local and Cloud. A new chat in a project backed by a cloud repository opens on Cloud; picking Cloud for a local project uses the matching cloud repository and connects it if needed.
- The First chat step picks a repository and opens a Cloud chat with a short guide and one-click prompts.
- Add repository opens a searchable palette: repositories grouped by GitHub account with avatars and update times, multi-select from the keyboard, connected repositories marked, and quick links to manage GitHub access, install on another account or refresh.
- GitHub connect finishes automatically: the confirmation page opens Zuse, which confirms only the connection it started.

### Changed

- Coding agent connections: one row per agent with a single action, sign-in inside the row (device code with copy and an Open sign-in page link, Claude setup token, or API key), and a menu for adding accounts or disconnecting.
- Update status is an icon button in the sidebar footer instead of a separate row.

### Fixed

- History search matches commit SHAs by prefix instead of fuzzy-matching every commit's SHA.

## 0.27.1 - 2026-11-19

### Added

- Remote access you choose and trust: phones pair by QR, link or SSH (tunnelling through SSH when the computer only listens locally), Wi-Fi and Tailscale/Headscale can be offered separately, and Settings → Remote access has one card with a styled pairing QR that switches to connected once the device pairs. `zuse pair --json` prints the pairing for scripts.

### Fixed

- Cloud works for signed-in accounts that don't use workspace sync: the cloud sidebar, Billing, Usage and new cloud chats no longer fail with "Sign in to access cloud workspaces" or "Could not load cloud workspaces".

## 0.27.0 - 2026-11-19

### Added

- Cloud plans billed in machine minutes: **Cloud** ($20) and **Cloud Max** ($50, machines up to 8 vCPU / 32 GB), with a $1 first-week trial and optional pay-as-you-go minutes up to a cap you set. Settings shows Cloud to signed-in accounts based on their subscription, with no restart.
- Redesigned Cloud onboarding, Billing, Usage, Repositories and GitHub settings, with plan cards, a Buy more minutes grid and one floating bar for unsaved changes.
- Archive cloud chats: the computer sleeps right away and is deleted after 7 days.
- **Open via SSH** lists the editors and terminals installed on your computer, plus Copy SSH command.
- Sidebar chat rows show Archive on hover, a cloud icon for cloud chats (green while running) and a details card with title, project, location and branch.
- Every Claude Code model is available in cloud chats.
- Zappers run on issues: each issue has one owner, a **Needs you** status for questions to you, done criteria, new avatars and a rebuilt Overview.
- Agents can show a plugin connect card in chat, and `/mcp` shows a card with the agent's MCP servers and your Zuse plugins.
- Plugin logos on mentions and plugin tool calls.
- Each agent's own `/` commands appear in the composer, with a per-agent **Provider commands** switch under Settings → Providers → Settings → Completion.
- Oh My Pi as a built-in agent provider.

### Changed

- Cloud chats behave like local chats: queued and sent messages appear instantly, a stopped queue shows **Queue paused** with Resume and resumes when you send a new message, and messages steer into a running turn when the agent supports it.
- One Cloud option in destination pickers, a simpler cloud chat header with agent tab icons and a live status color, and a single cloud computer card with status, resources, SSH and sync.
- Nested menus open to the side, and load and usage bars use dithered meters.
- Typing `zuse` in a terminal, or an agent running it, now prints help instead of opening a second window. Open the app with `zuse app`; the dock, Start menu, `zuse:` links and GNOME-style Linux launchers work as before. Mistyped commands such as `zuse commands` report an unknown command. On Linux launchers that do not record the started process (KDE, for example), the first launcher click after updating from 0.26.1 can do nothing: the previous version's installer writes the old desktop entry. That start repairs the entry, so the next click opens Zuse, or run `zuse app`.
- Name the chat's agent in the composer's empty `/` menu, so a command that only exists in another agent reads as that agent's catalog instead of a missing feature.
- Checkout diff review moves into the sidebar; pull request editing, filter tabs, the review toolbar, git glyphs, tabs and the working loader are refreshed.
- Attachment previews in the composer and chat: staged documents preview inline, sent images show as thumbnails and files as compact tiles.
- Render Markdown tables with compact rows, rounded borders, clearer headers, and better wrapping.
- Richer file previews, inline diffs in chat, and cards for generated images.
- Cloud settings cards use the same framed sections as the rest of Settings.
- The plugin sign-in page opens automatically, and the Plugins page explains why plugins are unavailable.

### Fixed

- Cloud computers never stay awake unnoticed: quiet computers sleep reliably, and machines are regularly reconciled with your account so leftovers are slept or removed.
- Cloud chats and settings update from pushed events instead of polling.
- The cloud tab shows its agent icon from the first frame, archived cloud chats stay hidden, and cloud repositories prepare reliably after a computer is resized or recreated.
- False account or server changes no longer block new cloud chats.
- Sending a command picked from the `/` menu in a new OpenCode 2.x chat no longer fails with "no longer available in this project" while OpenCode is still loading its command list.
- OpenCode 2.x answers its command catalog only after its config and plugins load; Zuse now waits for that list instead of reporting no commands, so commands like `/goal` appear in the composer.
- On Linux, an agent whose builds exhaust memory no longer takes the whole app down: each agent runs in its own systemd scope, and Zuse stops the agent using the most memory (with a notice in its chat) before the system's OOM handling kills the app.
- Keep the Settings Back to app button clickable on Windows by excluding it from the window-drag region.
- Archive chats that have open checkout terminals.
- More reliable update footer, restart flow and Linux self-updates, CLI and browser startup, desktop shutdown and standalone installs.

## 0.26.1 - 2026-11-15

### Added

- Choose Stable or Preview updates in General settings. Your selection is saved, preview versions are detected correctly, and switching tracks cancels stale downloads safely.
- First-run setup for agents, sign-in, MCP servers, and importing chats from previous Zuse and supported agent apps.
- Saved browser page zoom controls and keyboard shortcuts.
- A terminal-friendly standalone `zuse` command alongside desktop downloads.

### Changed

- Refined composer, model picker, attachment previews, file drops, and workspace menus.
- Improved pull request layout, review controls, and commit navigation, with automatic follow-up on failing checks and review feedback.
- A redesigned drag-to-Applications macOS installer.

### Fixed

- Correct browser page sizing on high-DPI Linux desktops.
- Avoid idle redraw loops when chat timestamps are ahead of the system clock.
- Preserve source context for imported and moved chats.

Includes the features and fixes from the earlier 0.26.0 previews.

## 0.26.0-preview.5 - 2026-11-11

### Added

- Search from the browser address bar, see local previews and recent pages on the browser home page, and mark up screenshots with a pen, boxes and arrows on macOS and Linux.
- Mermaid diagrams in pull request descriptions and comments.
- A Favorites view in the model picker, with reasoning, Fast mode and context options in a separate menu.
- Force delete for sessions whose archive fails, with a confirmation that explains what is removed.
- Codex chats can ask question cards outside Plan mode.
- Opt-in setup and compatibility checks for a separately installed Opcode computer-use runtime.
- A small runner game in the status strip while an agent works.

### Changed

- Zots are now called Zappers, with redrawn avatars, clearer thread status in the sidebar and archiving from thread rows.
- Workflow runs show as a compact summary in the transcript, and their agents open in the right pane.
- The pull request panel has a new header, a clearer checks list, and a merge menu with auto-merge and force merge.
- Earlier messages load inline as you scroll up, replacing the Load earlier messages button.
- The sidebar uses terminal-style loaders for running chats and projects.
- Cloud computers (beta) start faster, support SSH and local sync, and use browser-only sign-in.
- Release builds are cached and run in parallel, with Intel macOS cross-compiled on Apple silicon.

### Fixed

- Check for Updates no longer fails with connection refused; it reads the latest GitHub release.
- The pull request panel works with Ubuntu's packaged GitHub CLI.
- Native harness models use their real context windows instead of a 32K fallback, stream thinking separately, and no longer get single-character titles.
- Intel macOS release builds link the microphone permission helper correctly.

## 0.26.0-preview.4 - 2026-11-09

### Added

- Zots coordinators and a control SDK for driving Zuse programmatically.
- Use local CLI models and sign-ins in the Zuse harness.

### Changed

- Every release now ships all download formats together: DMG, Setup EXE, DEB, RPM and archives for each platform.
- Pick the fastest route to paired computers and refine mobile chat.
- Improve the workspace panel and terminal layout.
- Save permission choices as the default for new chats.
- Reduce idle agent retention.

## 0.26.0-preview.3 - 2026-11-09

### Added

- Inline UI blocks for agent-generated cards, charts, tables, steps and forms, with replies sent back into the conversation.
- Fold completed turns into expandable summaries, and show file mentions, attachments and handoff context as message chips.
- Native iOS and Android app sources with Rust remote-access integration. Mobile store downloads are not included in this desktop release.
- Create folders directly from the New project picker, and open Review in a side tab.

### Changed

- Refresh the workspace with dithered buttons, icons and working indicators, clearer pull request and chat status glyphs, translucent panes and a floating session card.
- Share Git status and pull request subscriptions across views, keep sidebar change counts live, and simplify the Git panel and inline review threads.
- Move updates into a quiet footer control with release notes, allow restart to wait for agents, preserve verified staged updates, and offer retry after installation failures.
- Start new worktrees from the latest remote commits with progress feedback.
- Archive threads by stopping their agents, subagents and background commands; keep the worktree when shutdown cannot complete safely.

### Fixed

- Prevent Linux file-watcher exhaustion by sharing workspace watches and bounding watcher allocation.
- Keep Git status fresh during long builds and preserve unrelated pull request action errors when subscriptions recover.
- Avoid a link-detector panic on non-ASCII text, and keep chat search above the transcript fade.
- Preserve drafts and retry failed UI-block replies, release inactive form views, and retain context-chip padding.
- Resume interrupted turns after an update restart without scheduling continuation after an ordinary quit or a user stop.

## 0.26.0-preview.2 - 2026-11-05

### Added

- Composer keyboard editing, a kill ring, saved drafts, sent-message history search, and emoji completion.
- Chat keyboard shortcuts, a shortcut reference dialog, and find in chat, including focused side-chat navigation.
- Streaming dictation that transcribes phrase by phrase while retaining draft text and cancellation controls.
- Browser-based Zuse sign-in with a fallback when the native loopback redirect is unavailable.
- A Muse Code sign-in action and translated setup guidance.
- Signed, notarized macOS DMGs and archives for Apple silicon and Intel, Windows Setup and portable ZIP, Linux DEB/RPM/archives for x64 and ARM64, and a checksum-verifying Linux terminal installer.

### Changed

- Plan mode is a separate composer control in the add menu, independent of agent access settings. The read-only access option is removed.
- Tool groups summarize their activity and show the running call. Empty projects are hidden and running background commands appear once.
- Interface translations and shared CJK font coverage include the new composer, shortcut, sign-in, and dictation controls.

### Fixed

- Preserve custom keyboard shortcuts, saved drafts, and the current draft when composer lists or dialogs are dismissed.
- Pass unmatched file globs through Claude's zsh commands without shell expansion errors.
- Keep saved runtime credentials in sync, retain plugin error codes, resolve pull requests through branch merge refs, and limit background-stop confirmation to the relevant chat and tasks.
- Use parsed naming replies for chat titles and exclude archived chats from update gating.

## 0.26.0 - 2026-11-03

The first stable release of the native Zuse app since 0.25.0. It also includes every change from the 0.25.1 previews.

### Added

- Downloads for Windows (x86_64, portable zip), macOS (Apple silicon, signed and notarized) and Linux (x86_64). The Windows zip is not code-signed yet, so SmartScreen asks for confirmation on first launch.
- Muse Code as a built-in agent provider: live model list, approvals, resume, interrupt, `/compact`, image attachments, and install and update through Meta's script.
- Interface languages: English, French, German, Simplified Chinese, Traditional Chinese, Japanese and Korean across the desktop app, browser and CLI, following the system language by default and switchable without losing drafts.
- Native Rust model harness: direct Responses, Messages, GenerateContent and Chat Completions transport, durable transition storage with recovery review, bounded child agents, concurrent independent reads, local skills and lazily pooled MCP connections. The production JavaScript model bridge is removed.
- New project palette: open a folder, clone a repository (search your GitHub repositories or paste a Git URL) or create an Empty, Next.js or Turborepo project, optionally published as a private GitHub repository. Cloning and scaffolding run in the background with progress, cancel and retry above the composer.
- Local stdio MCP servers in Plugins: add one by pasting its configuration; its tools reach every agent through the plugin gateway.
- Claude Code workflow runs appear as live phase boards with agent tiles, counts, timers and details.
- Saved approval rules: allow a tool for this chat or always for the project from the permission card, and review or remove rules in the permission inspector. Rules never exceed the chat's access mode.
- iOS Simulator and Android emulator pane beside chat, with device boot and shutdown, live frames, manual input and optional agent control.
- Pull request cards in chat with branch history, conflict previews, check status and resolve, ready and merge actions, plus a Create PR composer action.
- Pull request CI watching with failure notifications and opt-in automatic repairs, limited to three attempts per failure and never force-pushing.
- Private secret requests: agents can ask for a credential in a masked input and use it for one approved HTTPS request without it entering the model context or chat history.
- Background task tracking with per-task stop, and pull request updates on session cards.

### Changed

- Neutral grey theme in dark and light: a lighter base palette, a translucent sidebar set apart from the conversation panel, flat menus and dialogs, and sentence-case group headings.
- Command palette, folder browser and New project share one card with an inset results panel and every shortcut in the footer.
- Chat chrome: provider tiles for running agents, a single Thinking chip, the attached question tray above the composer, and the Zuse working indicator.

## 0.25.1 Preview 5 - 2026-10-26

### Fixed

- Use the existing Codex ChatGPT sign-in for composer dictation, matching Electron’s recording upload and transcription flow.
- Remove the speaker control, spoken-response settings, and local speech-model download/runtime.
- Keep microphone capture in memory, cancel uploads when dictation is cancelled, and preserve drafts on transcription failures.

## 0.25.1 Preview 4 - 2026-10-26

### Fixed

- Match the Electron composer’s skill suggestions with original monospace names, the stacked skill icon, compact single-line descriptions, and mouse selection.
- Keep advertised skill names in inserted chips while preserving their source identity and undo history.
- Search skill descriptions and abbreviated names, with bounded filtered results.

## 0.25.1 Preview 3 - 2026-10-26

### Changed

- Show Composer, Links, Thread names, and Worktrees directly in General settings.
- Match all 35 Electron keyboard commands and defaults, including separate chat, tab, and pane navigation, composer planning, and editor annotations.
- Import custom Electron keyboard rules during onboarding or from Keyboard Shortcuts, preserving rule order and disabled commands.

### Fixed

- Cloud uses the same account API endpoint as Electron; the previous endpoint has an expired TLS certificate.
- Bundle plugin logos for Stripe, PostHog, WorkOS, Customer.io, and Better Stack.
- Keep composer and editor shortcuts inside their input contexts, including when an embedded browser page has focus.

## 0.25.1 Preview 2 - 2026-10-26

### Added

- Native GPUI onboarding and Settings import from Electron, with profile review, optional settings, local backups, progress, and resumable imports.
- Import reports for unavailable attachments and preferences or local plugins that GPUI cannot yet apply; hosted plugins remain available through the same Zuse account.

### Changed

- Keep simple dictation beside the composer model selector, add system response playback, and remove live Codex orchestration controls from the desktop UI.
- Use provider marks instead of generic robot icons, keep missing CLIs out of the picker, and offer Gemini through the ACP adapter catalogue.
- Align review chrome with the main workspace, add file review markers and patch copy, and use the reference archive artwork.

### Fixed

- Floating notices no longer consume clicks on unrelated controls.
- Signed-out accounts show a Sign in label; the Cloud badge requires verified entitlement, and Cloud session failures no longer masquerade as a signed-out General account.
- Imported main chats now appear in project lists, with conversation tabs and archived threads grouped correctly.

## 0.25.1 - 2026-10-26

### Changed

- Refine the shared desktop and browser composer, navigation, project selection, and local and Cloud conversation creation flows.
- Clean up General, account, provider, model, plugin, and Remote access settings while preserving drafts and pending operations.
- Improve saved conversation and Cloud archives with search, paging, read-only previews, restore feedback, local file status, and backup recovery details.

### Added

- Shared recorded usage dashboards, cached model pricing, and provider history imports.
- Account-bound Cloud source preparation, model configuration, queued prompt feedback, and synchronized notification preferences.
- Local terminal selection for synchronized Cloud checkouts, with account ownership checks and archive/sign-out cleanup. The complete local-terminal UI lifecycle still requires acceptance testing.


## 0.25.0 - 2026-10-17

### Added

- Rust native desktop application, local engine, and GPU-rendered browser client with shared session and workspace protocols.
- Durable Zuse agent runtime with native coding tools, supervised commands, process notifications, persistent chat support, and recovery review with explicit retry controls.
- Encrypted model account storage, authorization services, and account settings in native and browser clients.
- Shared Zuse identity and hosted agent plugins, plus additional model provider integrations.
- Browser workspace editing, uploads, durable queues, image attachment previews, and structured tool activity.
- Persisted local tool results with paged transcript details and workspace diff review.

### Fixed

- Preserve conversation context when switching providers and background work across agent turn boundaries.
- Persist steering cancellation across stop and resume, and retain workspace ownership until host cleanup completes.
- Protect pending file edits and saves when navigating between workspace files.
- Complete local browser chat controls and native provider settings labels.
- Refine browser navigation and preserve in-progress work across connection interruptions and reconnects.

### Release scope

- Includes all changes on `main` through `4a41b7f85d7c924d480f6ab69ea96dc31574b12d`, with the 0.25.0 version update.
- Source release. This repository does not currently contain an installer publishing workflow. Platform and integration acceptance status remains documented in `internal-docs/acceptance.md`.
