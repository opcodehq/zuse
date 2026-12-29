### Added

- Let Zuse write the commit message in the Git panel, and the title and description in Create pull request. It follows your template, recent commits and your own instructions, and only fills in the fields. Choose the model in Settings → General → Writing.

### Changed

- The Git panel puts the changed files, the message and one main button on a single card, and Create pull request shows where the branch goes above the title and description. The panel is open when you open Diff.
- Diff opens on everything the branch adds, committed or not. Before, it opened on uncommitted changes and looked empty once the work was committed.

### Fixed

- Branch changes no longer include other people's work when your local copy of the base branch is out of date. On the base branch itself, they show what isn't pushed yet.
- On the web, an open menu keeps its highlighted row when its contents refresh, so Enter still chooses it.
