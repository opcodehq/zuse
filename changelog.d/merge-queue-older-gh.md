### Changed

- The merge queue no longer updates a branch and runs its checks again just because the base branch moved on. A pull request merges once its checks pass and it has no conflicts. Repositories that require up-to-date branches still get them, and stacks are still rebased.

### Fixed

- Pull requests no longer drop out of the merge queue with “Left the queue · view” on computers with an older GitHub CLI, such as the one Ubuntu ships. If the GitHub CLI is ever too old for something Zuse asks, Zuse says so.
