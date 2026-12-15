---
name: babysit-pr
description: Monitor a pull request through review and CI. Use when the user asks to monitor, watch, or babysit a PR.
---

# Babysit PR

## Waiting

Never write your own polling or `sleep` loop. Use one watcher per PR: handle
current checks and comments first, then run
`scripts/pr-wait <pr> --until green` from this skill's directory in the
background (exit 0 = green/merged, 1 = needs action, 2 = bad input).

Always pass `--until green`. The default, `ready`, waits for review bots this
repo does not use and never finishes. `green` does not look at review threads,
so check for unresolved ones yourself before calling the PR ready.

If a wake needs no action, end your turn silently (never post "still waiting").
If watching fails on GitHub rate limits, check
`gh api rate_limit --jq .resources.graphql` and use REST endpoints
(`gh api repos/<owner>/<repo>/pulls/<n>` and `.../commits/<sha>/check-runs`)
when GraphQL is low.

## Reviews and CI

- Act only on checks and comments newer than the latest push. Verify every bot
  finding against the code before changing anything, and separate real breaks
  from CI flakes.
- Read `.macroscope/check-run-agents/*.md` if present before replying to
  Macroscope findings.
- CodeRabbit is advisory: fix real bugs it catches, but never wait for it or
  hold a merge on it.
- Dismiss false positives or low-value asks with a written reason and resolve
  the thread (`leaving-pr-comments`).
- After fixing and proving an issue, commit and push it without asking. Push
  only to the PR's own branch, never to `main`.
- Keep the PR small: prove each fix, keep a permanent test only if it clears
  the repo's testing bar, and prefer deleting or narrowing code. If review
  fixes start growing the PR meaningfully, stop immediately and check with the
  user.

## Screenshots for frontend changes

If the PR changes anything a user can see (`crates/ui`, `crates/viewport`,
`apps/web-solid`, `apps/web`, `apps/marketing`, `apps/docs`, `apps/mobile`,
`apps/ios`, `apps/android`), its description must show screenshots of the
change before you call it ready. Keep good ones the author already added.
Retake any that a later push made out of date.

- **What to show:** each changed screen or state, with before and after when
  existing UI changed. Add light and dark, or narrow widths, only if the change
  affects them.
- **Desktop app:** run the closest fixture in `crates/ui/examples`; most take an
  output path by argument or environment variable (see the top of the file).
  On Linux run it under Xvfb, never on the user's own display.
- **Web app:** run it with `bash scripts/dev-web.sh`, or mount just the changed
  component as `apps/web-solid/e2e/fixtures` does. Capture with `openBrowser`
  and `page.screenshot` from `apps/web-solid/e2e/harness.mjs` (Node 22+).
- **Check them:** open every image. It must show the change, not be blank, and
  contain no secrets, private chats or personal details. This repo is public.

Keep images out of the PR's own commits. Push them to a separate
`<branch>-screenshots` branch, from the repo root, with the images in `$shots`:

```bash
branch=$(git branch --show-current)
idx=$(mktemp -u)
for f in "$shots"/*.png; do
  GIT_INDEX_FILE=$idx git update-index --add --cacheinfo \
    "100644,$(git hash-object -w "$f"),$(basename "$f")"
done
sha=$(git commit-tree "$(GIT_INDEX_FILE=$idx git write-tree)" -m "Screenshots for $branch")
rm -f "$idx"
git push --force origin "$sha:refs/heads/$branch-screenshots"
```

Each run replaces that branch, so include every image the description still
uses. Link them by commit, as
`https://raw.githubusercontent.com/<owner>/<repo>/<sha>/<file>.png`, where
`<owner>/<repo>` is the repo you pushed to. Add them under a `## Screenshots`
heading (a table for before and after), keep the rest of the description, and
save it with `gh api -X PATCH repos/<owner>/<repo>/pulls/<n> -F body=@<file>`.

If you cannot capture a screen, say which one and why in your report. Do not
call the PR ready as if it had screenshots.

## Base branch and merge

- Run `git fetch` and check `main` before calling the PR ready or merging.
  Rebase if `BEHIND`, `DIRTY`, or if new base commits touch this PR's files.
- If another PR makes this one obsolete, stop the watcher, report it, and ask before
  closing unless closure was authorized.
- Merge only if explicitly requested; otherwise stop the watcher and report that the PR
  is ready.
