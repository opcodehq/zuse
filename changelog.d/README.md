# Unreleased changes

Each pull request that changes something people notice adds one file here,
named after the change, such as `prompt-links.md`:

```md
### Added

- Prompt links: share a link that opens Zuse with a message already written.
```

Headings are `### Added`, `### Changed` and `### Fixed`; use only those you
need. Don't add the entry to `CHANGELOG.md`: every open pull request would then
edit the same lines and conflict. To reword an unreleased entry, edit its file.

"Prepare X.Y.Z" moves the files into `CHANGELOG.md` with
`python3 scripts/changelog.py release X.Y.Z`.
