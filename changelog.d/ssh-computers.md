### Added

- Add a computer over SSH. In Settings → Remote access, choose Add computer → SSH, pick a host from your `~/.ssh/config` or type `user@host`, and choose Add computer. Works from macOS, Windows and Linux; the other computer runs Linux or macOS. Zuse signs in with your own SSH keys, installs Zuse there if it's missing (a verified release matching your app, with no Python or sudo), starts it, pairs, and connects through SSH. Any machine you can `ssh` into works, including sandboxes and computers that only listen on localhost.
- Remote access shows your devices on a Map: this computer, every machine it uses or that uses it, and how each is reached (SSH, Wi-Fi, Tailscale, account or paired). Switch to List for the rows and their actions.
- Signing in to an agent on a computer added over SSH works from Settings → Providers: the sign-in page opens here and its return is carried to that computer. Install all installs every missing agent on the picked computer.
- Picking a computer that doesn't have the chat's project offers to clone it there right away.

### Fixed

- Sign-ins and API calls from Zuse on Linux now trust the system's certificates too, so they work behind TLS-inspecting proxies such as Docker Sandboxes.
- A computer added over SSH comes back after that computer restarts: Zuse starts Zuse there again when it stops answering.
