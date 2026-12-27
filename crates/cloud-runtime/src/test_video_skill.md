---
name: test-video
description: Test an app on this computer's desktop and put a short video of it on the pull request. Use after opening or updating a pull request that changes something a person can see or click, and whenever asked to try, demo, film or record an app.
---

# Test video

`zuse-computer` sees and uses this computer's desktop and films it. The result is a
short video with chapters and pass or fail marks, so a reviewer can see the change
work without running it.

Skip it when nothing visible changed, or when the user said not to post videos.

## Prepare
1. Read the diff. Pick the one flow that proves the change works. Add another only for a risky edge case.
2. Follow the repository's own testing instructions or skill if it has one.
3. Start the app and wait until it answers. Use test data and a test account. If something needs a login you don't have, ask for it.
4. `zuse-computer open http://localhost:3000` opens the browser and returns a picture. For other apps: `zuse-monitor launch COMMAND`, detached, then `zuse-computer see`.
5. Go through the flow once without filming. Fix what breaks. Film with different test data, or the browser's suggestions cover the page. Get the app back to its starting state and let it fill the screen: in the browser, `{"kind":"key","key":"F11"}`.

## See and act
- `zuse-computer see` prints the path of a picture. Open that file to look at it. Every x and y is a pixel in the last picture.
- `zuse-computer do '[...]'` sends up to 24 actions, waits for each to settle and prints a new picture. Send everything you already know in one call:

```sh
zuse-computer do '[{"kind":"click","x":412,"y":300},{"kind":"text","text":"Ada"},{"kind":"key","key":"Tab"},{"kind":"text","text":"Lovelace"}]'
```

- Actions: `click`, `doubleClick`, `rightClick`, `hover` (x, y); `drag` (x, y, toX, toY); `scroll` (amount, positive is down); `text` (text); `key` (key, such as `Return` or `Control_L+a`).
- `not_started` or `stopped` means the screen was not what you expected. Look at the new picture and go on from there. Never send the same list again.

## Film
```sh
zuse-computer record "Sign up with a new account"
zuse-computer step "Enter a first and last name"
zuse-computer do '[...]'
zuse-computer step "Create the account"
zuse-computer do '[...]'
zuse-computer see                                        # look at the result
zuse-computer check pass --title "Check the page greets Ada by name"
zuse-computer stop
```
- One chapter for each thing you do, and one for each check. Most videos have 3 to 8. The titles are listed beside the video, so keep them short and plain.
- Mark `pass` only for what you saw in the picture. If it is wrong, mark `fail` and say what happened. Then fix it and film again.
- Time you spend thinking is cut. Aim for under a minute of video.
- Never film secrets, private chats or customer data. The video may be public.

## Put it on the pull request
`zuse-computer post https://github.com/OWNER/REPO/pull/NUMBER` comments the video, drawn inside a player with its title, a chapter bar and the list of chapters.

- On a public repository it is a player, and anyone can watch it.
- On a private repository, or if GitHub refuses the upload, it is a moving preview that links to the video. Both are kept in the repository, so only people who can read it can open them.
- Post once per finished change, not on every push.

Then tell the user what you tested, what passed and failed, and give the link. If posting failed, say so and give the path of the video.
