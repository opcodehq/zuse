# Context: Heading of the sheet a review is sent from.
review-title = Finish your review

# Context: Review panel. $login (string): the GitHub account comments are posted as.
review-posts_as = Posts to GitHub as { $login }

# Context: Review panel, while GitHub is asked what this account may do.
review-checking = Checking your access…

# Context: Placeholder of a comment on lines of code.
review-comment_hint = Comment on this code

# Context: Placeholder of a reply to a review thread.
review-reply_hint = Write a reply

# Context: Accessible label of the + button beside a line of code.
review-comment_on_line = Comment on this line

# Context: Review verdict: feedback without approving or asking for changes.
review-verdict_comment = Comment

# Context: Review verdict.
review-verdict_approve = Approve

# Context: Review verdict.
review-verdict_request_changes = Request changes

# Context: Button that sends a review.
review-send = Submit review

# Context: Beside the button that sends a review, while there is nothing to send.
review-nothing_yet = Nothing written yet

# Context: Badge of a comment nobody else can see yet.
review-draft = Draft

# Context: Badge of a comment written on GitHub that hasn't been sent.
review-draft_on_github = Draft on GitHub

# Context: Badge on a file. $count (number): unsent comments in it.
review-file_drafts_plural =
    { $count ->
        [one] 1 draft
       *[other] { $count } drafts
    }

# Context: The lines a comment is about. $start, $end (string): line numbers.
review-lines = Lines { $start } to { $end }

# Context: Button that posts one comment to GitHub right away.
review-post_now = Post now

# Context: Tooltip of Post now.
review-post_now_detail = Posts only this comment to GitHub

# Context: Button that keeps a comment as a draft for the review.
review-add = Add to review

# Context: Button on a draft comment.
review-edit = Edit

# Context: Button on a draft comment.
review-delete = Delete

# Context: While a comment or a review is on its way to GitHub.
review-posting = Posting…

# Context: Button on a review thread, and the place of a comment that was a reply.
review-reply = Reply

# Context: Button on a review thread.
review-resolve = Resolve

# Context: Button on a resolved review thread.
review-reopen = Reopen

# Context: State of a review thread.
review-resolved = Resolved

# Context: Checkbox on a file that changed since it was marked as viewed.
review-viewed_changed = Changed since viewed

# Context: Review panel. $count (number): comments whose lines are gone after new commits.
review-misplaced_plural =
    { $count ->
        [one] 1 comment no longer fits the changes, so it won’t be sent.
       *[other] { $count } comments no longer fit the changes, so they won’t be sent.
    }

# Context: Button on a comment that no longer fits: quote it in the summary.
review-move_to_summary = Move to summary

# Context: Button on a comment that no longer fits.
review-copy = Copy

# Context: Review panel. $count (number): unsent comments of a review this account began on GitHub.
review-started_on_github_plural =
    { $count ->
        [one] You started a review on GitHub with 1 comment. GitHub takes only one at a time.
       *[other] You started a review on GitHub with { $count } comments. GitHub takes only one at a time.
    }

# Context: Button: bring the review begun on GitHub into Zuse.
review-import = Continue it here

# Context: Why approving isn't possible.
review-blocked_own = GitHub doesn’t let you approve or request changes on your own pull request.

# Context: Why commenting isn't possible.
review-blocked_locked = This conversation is locked. Only people who can write to the repository can comment.

# Context: Why commenting isn't possible.
review-blocked_archived = This repository is archived, so nobody can comment.

# Context: Why commenting isn't possible.
review-blocked_sign_in = This GitHub sign-in can only read this repository. Sign in with one that can comment.

# Context: Why commenting or approving isn't possible.
review-blocked_unknown = GitHub doesn’t let this account do that here.

# Context: After a refused attempt.
review-problem_rate_limited = GitHub’s request limit is reached. Nothing changed on GitHub. Try again later.

# Context: After a failed attempt.
review-problem_offline = GitHub couldn’t be reached. Nothing changed there.

# Context: After a refused attempt.
review-problem_signed_out = GitHub needs you to sign in again. Nothing changed there.

# Context: After a refused attempt.
review-problem_not_allowed = GitHub doesn’t let this account do that. Nothing changed there.

# Context: A review wasn't sent because the pull request changed meanwhile.
review-problem_new_commits = This pull request has new commits. Nothing was posted. Look at them, then send again.

# Context: A review wasn't sent because its drafts changed in another window.
review-problem_changed = This review was changed in another window. Nothing was posted. Look it over, then send again.

# Context: A review wasn't sent because the lines of a comment are gone.
review-problem_misplaced = A comment no longer fits the changes. Nothing was posted. Open your review to see which.

# Context: A review wasn't sent because another one is open on GitHub.
review-problem_started_on_github = You already started a review on GitHub. Nothing was posted. Open your review to continue it here.

# Context: The connection broke while sending, and it is certain that nothing arrived.
review-problem_interrupted = The connection to GitHub broke. Nothing was posted, and your drafts are still here.

# Context: The connection broke at the last step, and Zuse is finding out whether the review arrived.
review-problem_unconfirmed = The connection to GitHub broke at the last step. Zuse is checking whether this arrived, and won’t post it twice.

# Context: GitHub said no without a reason.
review-problem_refused = GitHub refused this. Nothing changed there.

# Context: GitHub said no. $detail (string): its own words, in English.
review-problem_refused_with = GitHub refused this: { $detail }

# Context: The computer that keeps the drafts can't be reached.
review-disconnected = Zuse can’t reach the computer that keeps this review. What you typed isn’t saved yet.

# Context: The computer that sends the review went away while sending.
review-disconnected_sending = Zuse lost the computer that posts this. It will show here whether it was posted once it’s back.

# Context: Confirmation after sending a review.
review-sent_comment = Review sent

# Context: Confirmation after approving.
review-sent_approve = You approved these changes

# Context: Confirmation after requesting changes.
review-sent_request_changes = You requested changes

# Context: Link to what was sent.
review-open_on_github = Open on GitHub

# Context: Bar under the changes: opens the sheet where a review gets its verdict and is sent.
review-finish = Finish review

# Context: Bar under the changes. $viewed, $total (string): files marked as viewed, and all files.
review-viewed_count = { $viewed } of { $total } viewed

# Context: Bar under the changes, once every file is marked as viewed.
review-viewed_all = All viewed

# Context: Tooltip of the number of drafts: a press goes to the next one in the changes.
review-next_draft = Go to the next draft

# Context: Button that opens the review, after sending it with the verdict Comment.
review-done_comment = Reviewed

# Context: Button that opens the review, after approving.
review-done_approve = Approved

# Context: Button that opens the review, after requesting changes.
review-done_request_changes = Changes requested

# Context: Placeholder of the summary of a review.
review-summary_hint = Leave a comment

# Context: What the verdict Comment does.
review-detail_comment = Submit general feedback without explicit approval.

# Context: What the verdict Approve does.
review-detail_approve = Submit feedback and approve merging these changes.

# Context: What the verdict Request changes does.
review-detail_request_changes = Submit feedback that must be addressed before merging.

# Context: What looks like a text field under a review thread. A press starts a reply.
review-reply_field = Reply…

# Context: After sending a review. $count (number): the comments that went with it.
review-sent_count_plural =
    { $count ->
        [one] 1 comment
       *[other] { $count } comments
    }

# Context: Button after sending a review: start another one.
review-write_another = Write another

# Context: Button on a review thread: hand it to the agent by adding it to the chat’s message box. Sends nothing yet.
review-address = Address

# Context: Tooltip of Address.
review-address_detail = Adds this comment to your message for the agent to fix

# Context: State of a review thread whose lines changed since it was written.
review-outdated = Outdated

# Context: Chip on a chat message holding one review thread. $place (string): file name and line.
review-comment_on = Comment on { $place }

# Context: Chip on a chat message holding one comment. $author (string): GitHub account.
review-comment_from = Comment from { $author }

# Context: Badge beside the number of comments. $count (number): review threads that are unresolved and still about current code.
review-open_plural =
    { $count ->
        [one] 1 open
       *[other] { $count } open
    }

# Context: Chip on a chat message, and spoken label. $count (number): open review threads.
review-open_comments_plural =
    { $count ->
        [one] 1 open comment
       *[other] { $count } open comments
    }

# Context: Button over the conversation. $count (number): open review threads it adds to the chat’s message box.
review-add_open_plural =
    { $count ->
        [one] Add 1 open to chat
       *[other] Add { $count } open to chat
    }

# Context: Folded review threads, followed by how many are resolved. $count (number): outdated ones.
review-outdated_plural =
    { $count ->
        [one] 1 outdated
       *[other] { $count } outdated
    }

# Context: Folded review threads. $count (number): resolved ones.
review-resolved_plural =
    { $count ->
        [one] 1 resolved
       *[other] { $count } resolved
    }
