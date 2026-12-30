review-title = 完成审查

review-posts_as = 以 { $login } 的身份发布到 GitHub

review-checking = 正在检查你的权限…

review-comment_hint = 评论这段代码

review-reply_hint = 写回复

review-comment_on_line = 评论这一行

review-verdict_comment = 评论

review-verdict_approve = 批准

review-verdict_request_changes = 请求更改

review-send = 提交审查

review-nothing_yet = 尚未填写内容

review-draft = 草稿

review-draft_on_github = GitHub 上的草稿

review-file_drafts_plural =
    { $count ->
       *[other] { $count } 条草稿
    }

review-lines = 第 { $start } 至 { $end } 行

review-post_now = 立即发布

review-post_now_detail = 仅将此评论发布到 GitHub

review-add = 添加到审查

review-edit = 编辑

review-delete = 删除

review-posting = 正在发布…

review-reply = 回复

review-resolve = 解决

review-reopen = 重新打开

review-resolved = 已解决

review-viewed_changed = 查看后有更改

review-misplaced_plural =
    { $count ->
       *[other] { $count } 条评论不再与更改对应，因此不会发送。
    }

review-move_to_summary = 移到摘要

review-copy = 复制

review-started_on_github_plural =
    { $count ->
       *[other] 你已在 GitHub 上开始了一次审查，含 { $count } 条评论。GitHub 一次只允许一个。
    }

review-import = 在此继续

review-blocked_own = GitHub 不允许批准自己的拉取请求或对其请求更改。

review-blocked_locked = 此对话已锁定。只有拥有写入权限的人可以评论。

review-blocked_archived = 此仓库已归档，任何人都无法评论。

review-blocked_sign_in = 此 GitHub 登录只能读取该仓库。请使用可以评论的登录。

review-blocked_unknown = GitHub 不允许此账户在此执行该操作。

review-problem_rate_limited = 已达到 GitHub 的请求上限。GitHub 上没有任何更改。请稍后重试。

review-problem_offline = 无法连接 GitHub。GitHub 上没有任何更改。

review-problem_signed_out = 需要重新登录 GitHub。GitHub 上没有任何更改。

review-problem_not_allowed = GitHub 不允许此账户执行该操作。GitHub 上没有任何更改。

review-problem_new_commits = 此拉取请求有新的提交。未发布任何内容。请先查看，然后重新发送。

review-problem_changed = 此审查已在其他窗口中更改。未发布任何内容。请检查后重新发送。

review-problem_misplaced = 有一条评论不再与更改对应。未发布任何内容。打开审查查看是哪一条。

review-problem_started_on_github = 你已在 GitHub 上开始了一次审查。未发布任何内容。打开审查即可在此继续。

review-problem_interrupted = 与 GitHub 的连接中断。未发布任何内容，你的草稿仍在这里。

review-problem_unconfirmed = 最后一步时与 GitHub 的连接中断。Zuse 正在确认是否已送达，不会重复发布。

review-problem_refused = GitHub 拒绝了此操作。GitHub 上没有任何更改。

review-problem_refused_with = GitHub 拒绝了此操作：{ $detail }

review-disconnected = Zuse 无法连接保存此审查的电脑。你输入的内容尚未保存。

review-disconnected_sending = Zuse 与负责发布的电脑断开了连接。恢复后会在此显示是否已发布。

review-sent_comment = 审查已发送

review-sent_approve = 你已批准这些更改

review-sent_request_changes = 你已请求更改

review-open_on_github = 在 GitHub 上打开

review-finish = 完成审查

review-viewed_count = 已查看 { $viewed } / { $total }

review-viewed_all = 已全部查看

review-next_draft = 前往下一条草稿

review-done_comment = 已审查

review-done_approve = 已批准

review-done_request_changes = 已请求更改

review-summary_hint = 留下评论

review-detail_comment = 提交一般反馈，不明确批准。

review-detail_approve = 提交反馈并批准合并这些更改。

review-detail_request_changes = 提交合并前必须处理的反馈。

review-reply_field = 回复…

review-sent_count_plural =
    { $count ->
       *[other] { $count } 条评论
    }

review-write_another = 再写一次

review-address = 交给智能体

review-address_detail = 将此评论添加到你的消息，由智能体处理

review-outdated = 已过时

review-comment_on = { $place } 的评论

review-comment_from = { $author } 的评论

review-open_plural =
    { $count ->
       *[other] { $count } 条未解决
    }

review-open_comments_plural =
    { $count ->
       *[other] { $count } 条未解决的评论
    }

review-add_open_plural =
    { $count ->
       *[other] 将 { $count } 条未解决的评论添加到聊天
    }

review-outdated_plural =
    { $count ->
       *[other] { $count } 条已过时
    }

review-resolved_plural =
    { $count ->
       *[other] { $count } 条已解决
    }
