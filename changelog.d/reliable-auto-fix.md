### Fixed

- Auto-fix now runs on pull requests linked to their chat. It used to wait for failure notices that never came.
- Pull requests a chat opens get Auto-fix by default again, even when Zuse showed the pull request before the chat had finished.
- Auto-fix no longer switches itself off when a branch is renamed, there are uncommitted changes, or the chat is archived for a while. It waits, says what for, and carries on.
- Turning on Auto-fix works when another chat had it for the same pull request, and for several pull requests from one chat. When it can't be turned on, the row says why instead of "Couldn't update".
