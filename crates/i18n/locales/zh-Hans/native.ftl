# Rust app additions. Draft translations; native-speaker screen review is pending.

# Context: application-owned interface text; do not translate paths or product names.
native-about_zuse = 关于 { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-app_updates = 应用更新

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests = 拉取请求

# Context: application-owned interface text; do not translate paths or product names.
native-all_pull_requests = 所有拉取请求

# Context: application-owned interface text; do not translate paths or product names.
native-open_repository = 打开仓库

# Context: application-owned interface text; do not translate paths or product names.
native-this_device = 此设备

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_pull_requests = 刷新拉取请求

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests_to_show = 要显示的拉取请求

# Context: application-owned interface text; do not translate paths or product names.
native-loading_pull_requests = 正在加载拉取请求

# Context: application-owned interface text; do not translate paths or product names.
native-clear_search = 清除搜索

# Context: application-owned interface text; do not translate paths or product names.
native-add_comment = 添加评论

# Context: application-owned interface text; do not translate paths or product names.
native-posting_comment = 正在发表评论

# Context: application-owned interface text; do not translate paths or product names.
native-choose_folder = 选择文件夹…

# Context: application-owned interface text; do not translate paths or product names.
native-no_repository_selected = 未选择仓库

# Context: application-owned interface text; do not translate paths or product names.
native-loading_history = 正在加载历史记录…

# Context: application-owned interface text; do not translate paths or product names.
native-finding_a_checkout = 正在查找检出的工作目录…

# Context: application-owned interface text; do not translate paths or product names.
native-add_project_on_this_device = 在此设备上添加项目

# Context: application-owned interface text; do not translate paths or product names.
native-set_up_dictation = 设置听写

# Context: application-owned interface text; do not translate paths or product names.
native-none = 无

# Context: application-owned interface text; do not translate paths or product names.
native-settings_sections = 设置分类

# Context: application-owned interface text; do not translate paths or product names.
native-drop_here_to_unpin = 拖到此处取消固定

# Context: application-owned interface text; do not translate paths or product names.
native-later = 稍后

# Context: application-owned interface text; do not translate paths or product names.
native-start_fresh = 全新开始

# Context: application-owned interface text; do not translate paths or product names.
native-fork_chat = 分叉聊天

# Context: transcript, tooltip of the pencil under a message you sent: the chat goes back to before it, and its text returns to the message box.
native-edit_from_here = 从这里编辑

# Context: dialog title before going back to an earlier message.
native-rewind_title = 从这里编辑？

# Context: same dialog.
native-rewind_body = 聊天和智能体会回到这条消息之前。在发送新内容之前，你可以撤销。

# Context: same dialog, when the agent is working.
native-rewind_stops_work = 智能体仍在工作，它会停止。

# Context: same dialog, heading of a list of files. $count (number).
native-rewind_files_changed_plural =
    { $count ->
        [one] 此后有 1 个文件发生更改
       *[other] 此后有 { $count } 个文件发生更改
    }

# Context: same dialog, last line of that list. $count (number): files not named.
native-rewind_more_files_plural =
    { $count ->
        [one] 还有 1 个
       *[other] 还有 { $count } 个
    }

# Context: same dialog, under the list of files.
native-rewind_files_note = 还原文件也会撤销你自己的编辑。提交、推送以及此文件夹之外的内容会保留。

# Context: same dialog, button: go back and leave the files as they are now.
native-rewind_keep_files = 保留文件

# Context: same dialog, button: go back and return the files to how they were before the message.
native-rewind_put_back = 还原文件

# Context: same dialog, button when files stay as they are.
native-rewind_go_back = 返回

# Context: same dialog, why files can't be put back.
native-rewind_files_no_worktree = 你的文件保持现状。Zuse 只能在工作树中还原文件。

# Context: same dialog, why files can't be put back.
native-rewind_files_shared = 另一个聊天正在使用此工作树，因此你的文件保持现状。

# Context: same dialog, why files can't be put back. A Git merge or rebase stopped at conflicts.
native-rewind_files_conflicts = 合并或变基尚未完成，因此你的文件保持现状。

# Context: same dialog, why files can't be put back.
native-rewind_files_no_copy = 你的文件保持现状。Zuse 没有这条消息之前的文件副本。

# Context: composer tray, next to Undo. $count (number): sent messages removed from the chat.
native-rewind_went_back_plural =
    { $count ->
        [one] 已返回 1 条消息
       *[other] 已返回 { $count } 条消息
    }

# Context: composer tray, after "Went back 1 message": the files were put back as well.
native-rewind_files_too = 文件也已还原

# Context: notice after going back or undoing it. $names (string): file paths.
native-rewind_files_left = 保持不变：{ $names }

# Context: notice when an agent chat could not go back to an earlier message. $error (string): why.
native-rewind_failed = 无法返回：{ $error }

# Context: notice when going back could not be undone. $error (string): why.
native-rewind_undo_failed = 无法撤销：{ $error }

# Context: application-owned interface text; do not translate paths or product names.
native-preview_generated_image = 预览生成的图片

# Context: application-owned interface text; do not translate paths or product names.
native-loading_generated_image = 正在加载生成的图片…

# Context: application-owned interface text; do not translate paths or product names.
native-generated_image_unavailable = 生成的图片不可用

# Context: application-owned interface text; do not translate paths or product names.
native-loading_saved_conversation = 正在加载已保存的对话…

# Context: application-owned interface text; do not translate paths or product names.
native-notice = 提示

# Context: application-owned interface text; do not translate paths or product names.
native-voice_unavailable = 语音不可用

# Context: application-owned interface text; do not translate paths or product names.
native-type_on_device = 在设备上输入…

# Context: application-owned interface text; do not translate paths or product names.
native-checking_this_host = 正在检查此主机…

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agents_to_control_devices = 允许智能体控制设备

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agent_control = 允许智能体控制

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_device = 正在准备设备…

# Context: application-owned interface text; do not translate paths or product names.
native-pull_request_sections = 拉取请求分类

# Context: application-owned interface text; do not translate paths or product names.
native-open_review_comment_on_github = 在 GitHub 上打开审查评论

# Context: application-owned interface text; do not translate paths or product names.
native-or_enter_a_website_address = 或输入网站地址

# Context: application-owned interface text; do not translate paths or product names.
native-enter_a_website_address = 输入网站地址

# Context: application-owned interface text; do not translate paths or product names.
native-go_to_address = 前往地址

# Context: application-owned interface text; do not translate paths or product names.
native-opens_in_your_default_browser = 在默认浏览器中打开

# Context: application-owned interface text; do not translate paths or product names.
native-unarchive_thread = 取消归档线程

# Context: application-owned interface text; do not translate paths or product names.
native-loading_permissions = 正在加载权限…

# Context: application-owned interface text; do not translate paths or product names.
native-deny_this_action = 拒绝此操作

# Context: application-owned interface text; do not translate paths or product names.
native-allow_for_this_chat = 对此聊天允许

# Context: application-owned interface text; do not translate paths or product names.
native-always_allow_in_this_project = 在此项目中始终允许

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules = 已保存的权限规则…

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules_c6bd67ad = 已保存的权限规则

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_chat_choices = 刷新已保存的聊天选项

# Context: application-owned interface text; do not translate paths or product names.
native-dictation = 听写

# Context: application-owned interface text; do not translate paths or product names.
native-microphone = 麦克风

# Context: application-owned interface text; do not translate paths or product names.
native-shortcut = 快捷键

# Context: application-owned interface text; do not translate paths or product names.
native-voice = 语音

# Context: application-owned interface text; do not translate paths or product names.
native-fuzzy_workspace_file_results = 工作区文件模糊搜索结果

# Context: application-owned interface text; do not translate paths or product names.
native-showing_the_first_200_matches = 显示前 200 个匹配项

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_file_tree = 工作区文件树

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_files = 工作区文件

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_now = 立即刷新

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_workspace_files_now = 立即刷新工作区文件

# Context: application-owned interface text; do not translate paths or product names.
native-keep_open = 保持打开

# Context: application-owned interface text; do not translate paths or product names.
native-keep_editing = 继续编辑

# Context: application-owned interface text; do not translate paths or product names.
native-reload_from_disk = 从磁盘重新加载

# Context: application-owned interface text; do not translate paths or product names.
native-discard_reload = 放弃并重新加载

# Context: application-owned interface text; do not translate paths or product names.
native-open_links_in_zuse = 在 { -brand-name } 中打开链接

# Context: application-owned interface text; do not translate paths or product names.
native-conversation_width = 对话宽度

# Context: application-owned interface text; do not translate paths or product names.
native-background_zoom = 背景缩放

# Context: application-owned interface text; do not translate paths or product names.
native-apply = 应用

# Context: application-owned interface text; do not translate paths or product names.
native-close_background_adjustment = 关闭背景调整

# Context: application-owned interface text; do not translate paths or product names.
native-imported = 已导入

# Context: application-owned interface text; do not translate paths or product names.
native-linked = 已关联

# Context: application-owned interface text; do not translate paths or product names.
native-accent_color = 强调色

# Context: application-owned interface text; do not translate paths or product names.
native-match_wallpaper_colors = 匹配壁纸颜色

# Context: application-owned interface text; do not translate paths or product names.
native-glass = 毛玻璃

# Context: application-owned interface text; do not translate paths or product names.
native-new_thread_background = 新线程背景

# Context: application-owned interface text; do not translate paths or product names.
native-wallpaper_folder = 壁纸文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-background_effect = 背景效果

# Context: application-owned interface text; do not translate paths or product names.
native-check_permissions_again = 重新检查权限

# Context: application-owned interface text; do not translate paths or product names.
native-appshots = 应用截图

# Context: application-owned interface text; do not translate paths or product names.
native-capture = 截图

# Context: application-owned interface text; do not translate paths or product names.
native-rename_device = 重命名设备

# Context: application-owned interface text; do not translate paths or product names.
native-other_devices = 其他设备

# Context: application-owned interface text; do not translate paths or product names.
native-autosave = 自动保存

# Context: application-owned interface text; do not translate paths or product names.
native-autosave_delay = 自动保存延迟

# Context: application-owned interface text; do not translate paths or product names.
native-show_hidden_and_ignored_files = 显示隐藏和忽略的文件

# Context: application-owned interface text; do not translate paths or product names.
native-session_sounds = 会话提示音

# Context: application-owned interface text; do not translate paths or product names.
native-task_completed = 任务已完成

# Context: application-owned interface text; do not translate paths or product names.
native-input_required = 需要输入

# Context: application-owned interface text; do not translate paths or product names.
native-errors_and_disconnections = 错误和断开连接

# Context: application-owned interface text; do not translate paths or product names.
native-desktop_notifications = 桌面通知

# Context: application-owned interface text; do not translate paths or product names.
native-agent_updates = 智能体更新

# Context: application-owned interface text; do not translate paths or product names.
native-only_when_in_the_background = 仅在后台时

# Context: application-owned interface text; do not translate paths or product names.
native-relay = 中继

# Context: application-owned interface text; do not translate paths or product names.
native-start_when_zuse_opens = 打开 { -brand-name } 时启动

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_when_zuse_opens = 打开 { -brand-name } 时启动中继

# Context: application-owned interface text; do not translate paths or product names.
native-relay_url = 中继 URL

# Context: application-owned interface text; do not translate paths or product names.
native-host_credential = 主机凭据

# Context: application-owned interface text; do not translate paths or product names.
native-thread_naming = 线程命名

# Context: Git panel: button beside a wand; a model writes the commit message, or the pull request's title and description.
native-git_write = 撰写

# Context: Git panel: tooltip of the button that writes a commit message from the staged changes.
native-git_write_commit = 根据已暂存的更改撰写提交信息

# Context: Git panel: the same button when nothing is staged.
native-git_write_stage_first = 暂存更改后即可撰写提交信息

# Context: Git panel, Create pull request: tooltip of the button that writes both fields.
native-git_write_pull_request = 撰写标题和描述

# Context: Git panel: written text took the place of what the person had typed. Followed by an Undo button.
native-git_write_replaced = 已替换你输入的内容。

# Context: Git panel: the reply could not be used.
native-git_write_failed = 无法读取文本。请重试。

# Context: Git panel: no text came in time.
native-git_write_timed_out = 撰写时间过长。请重试。

# Context: Git panel, number of changed files. $count (number).
native-git_changes_plural =
    { $count ->
        [one] 1 项更改
       *[other] { $count } 项更改
    }

# Context: Git panel, how many of the changed files are staged. $count (string).
native-git_staged = 已暂存 { $count } 项

# Context: Git panel, button that commits the staged files. $count (number).
native-git_commit_files_plural =
    { $count ->
        [one] 提交 1 个文件
       *[other] 提交 { $count } 个文件
    }

# Context: Create pull request, the base branch field while it is empty.
native-git_default_branch = 默认分支

# Context: Create pull request, the button that opens it.
native-git_create = 创建

# Context: Create pull request, link that shows a field for another base repository.
native-git_other_repository = 其他仓库…

# Context: Diff tab, title when a branch has no changes. $base (string): branch it is compared with.
native-diff_nothing_new = 与 { $base } 相比没有新更改

# Context: Diff tab, title when the branch itself is the base and has no changes. $base (string).
native-diff_nothing_new_on = { $base } 上没有新更改

# Context: Diff tab, line under the title when there are no changes.
native-diff_nothing_new_hint = 编辑和提交会显示在这里。

# Context: Diff tab, title when the working tree is clean.
native-diff_all_committed = 所有更改均已提交

# Context: Diff tab, title when the latest turn changed no files.
native-diff_nothing_this_turn = 本轮没有更改

# Context: Diff tab, button under an empty view.
native-diff_show_branch = 显示分支更改

# Context: Settings, General: heading for the short text Zuse writes itself.
native-writing = 撰写

# Context: Settings, General: the model that writes short text.
native-writing_model = 撰写模型

# Context: Settings, General: under "Writing model".
native-writing_model_description = 为会话命名，并撰写提交信息和拉取请求。默认由每个会话自己的智能体使用小模型完成。

# Context: Settings, General: the person's own instructions for written commit messages and pull requests.
native-git_instructions = 提交和拉取请求说明

# Context: Settings, General: under "Commit and pull request instructions".
native-git_instructions_description = Zuse 在这台电脑上撰写提交信息或拉取请求时都会遵循。

# Context: Settings, General: example instructions in the empty field.
native-git_instructions_placeholder = 例如：使用 Conventional Commits，描述保持简短。

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_naming_choice = 刷新已保存的命名选项

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_folder = 使用此文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-use_the_default_worktree_location = 使用默认工作树位置

# Context: application-owned interface text; do not translate paths or product names.
native-choose_worktree_folder = 选择工作树文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-custom_worktree_location = 自定义工作树位置

# Context: application-owned interface text; do not translate paths or product names.
native-retry_loading_accounts = 重试加载账户

# Context: application-owned interface text; do not translate paths or product names.
native-delete_cloud_chat = 删除云端聊天？

# Context: application-owned interface text; do not translate paths or product names.
native-copy_install_command = 复制安装命令

# Context: application-owned interface text; do not translate paths or product names.
native-retry_updates = 重试更新

# Context: application-owned interface text; do not translate paths or product names.
native-hosted_plugins = 托管插件

# Context: application-owned interface text; do not translate paths or product names.
native-send_messages_with = 发送消息方式

# Context: application-owned interface text; do not translate paths or product names.
native-compact_mode = 紧凑模式

# Context: application-owned interface text; do not translate paths or product names.
native-compact_model_picker = 紧凑模型选择器

# Context: application-owned interface text; do not translate paths or product names.
native-stop_agent_with_escape = 按 Escape 停止智能体

# Context: application-owned interface text; do not translate paths or product names.
native-stop_active_agent_with_escape = 按 Escape 停止活动智能体

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer = 直接引导

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer_description = 按 Enter 立即发送给正在运行的智能体。Alt+Enter 始终加入队列。

# Context: application-owned interface text; do not translate paths or product names.
native-steer_message = 发送消息以引导

# Context: application-owned interface text; do not translate paths or product names.
native-press_esc_again_to_clear = 再按一次 Esc 清除

# Context: application-owned interface text; do not translate paths or product names.
native-draft_stashed = 草稿已暂存

# Context: application-owned interface text; do not translate paths or product names.
native-stashed_drafts = 暂存的草稿

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_stashed = 尚无暂存内容

# Context: application-owned interface text; do not translate paths or product names.
native-search_sent_messages = 搜索已发送的消息…

# Context: application-owned interface text; do not translate paths or product names.
native-sent_messages = 已发送的消息

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_messages = 没有匹配的消息

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_to_search = 还没有已发送的消息

# Context: application-owned interface text; do not translate paths or product names.
native-remove_attachments_before_stashing = 暂存此草稿前请先移除附件。

# Context: application-owned interface text; do not translate paths or product names.
native-emoji = 表情符号

# Context: application-owned interface text; do not translate paths or product names.
native-open_pull_requests_in = 打开拉取请求的位置

# Context: application-owned interface text; do not translate paths or product names.
native-move_chats_and_settings_from_electron = 从 Electron 迁移聊天和设置

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron = 从 Electron 导入

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron_f24edf6b = 从 Electron 导入…

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_sync = 工作区同步

# Context: application-owned interface text; do not translate paths or product names.
native-delete_action = 删除操作

# Context: application-owned interface text; do not translate paths or product names.
native-drop_sessions_here = 将会话拖到此处

# Context: application-owned interface text; do not translate paths or product names.
native-switching = 正在切换…

# Context: application-owned interface text; do not translate paths or product names.
native-new_side_chat = 新建侧边聊天

# Context: application-owned interface text; do not translate paths or product names.
native-add_action = 添加操作

# Context: application-owned interface text; do not translate paths or product names.

# Context: application-owned interface text; do not translate paths or product names.
native-open_voice = 打开语音

# Context: application-owned interface text; do not translate paths or product names.
native-end_voice = 结束语音

# Context: application-owned interface text; do not translate paths or product names.
native-create_private_github_repository = 创建私有 GitHub 仓库

# Context: application-owned interface text; do not translate paths or product names.
native-clone_from_url = 从 URL 克隆

# Context: application-owned interface text; do not translate paths or product names.
native-load_more_repositories = 加载更多仓库

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspace_details = 云端工作区详情

# Context: application-owned interface text; do not translate paths or product names.
native-pause_workspace = 暂停工作区

# Context: application-owned interface text; do not translate paths or product names.
native-copy_local_sync_folder = 复制本地同步文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-retry_sync = 重试同步

# Context: application-owned interface text; do not translate paths or product names.
native-view_options = 视图选项

# Context: application-owned interface text; do not translate paths or product names.
native-create_section = 创建分区

# Context: application-owned interface text; do not translate paths or product names.
native-clear_project_filter = 清除项目筛选

# Context: application-owned interface text; do not translate paths or product names.
native-filter_by_project = 按项目筛选

# Context: application-owned interface text; do not translate paths or product names.
native-loading_locations = 正在加载位置…

# Context: application-owned interface text; do not translate paths or product names.
native-cleaning_up_local_files = 正在清理本地文件…

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_project = 打开项目

# Context: application-owned interface text; do not translate paths or product names.
native-open_folder = 打开文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-open_terminal = 打开终端

# Context: application-owned interface text; do not translate paths or product names.
native-loading_files = 正在加载文件…

# Context: application-owned interface text; do not translate paths or product names.
native-open_visual = 打开可视内容

# Context: application-owned interface text; do not translate paths or product names.
native-reopen_visual = 重新打开可视内容

# Context: application-owned interface text; do not translate paths or product names.
native-opening_visual = 正在打开可视内容…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_group = 交互组

# Context: application-owned interface text; do not translate paths or product names.
native-visual_tabs = 可视内容标签页

# Context: application-owned interface text; do not translate paths or product names.
native-unsupported_visual_element = 不支持的可视元素

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_canvas = 正在准备画布…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_canvas = 交互画布

# Context: application-owned interface text; do not translate paths or product names.
native-end_call = 结束通话

# Context: application-owned interface text; do not translate paths or product names.
native-resize_sidebar = 调整侧边栏大小

# Context: application-owned interface text; do not translate paths or product names.
native-managed_by_this_computer = 由此计算机管理

# Context: application-owned interface text; do not translate paths or product names.
native-browse_folders = 浏览文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-use_default = 使用默认值

# Context: application-owned interface text; do not translate paths or product names.
native-loading_folders = 正在加载文件夹…

# Context: application-owned interface text; do not translate paths or product names.
native-no_subfolders = 没有子文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-enlarge_image = 放大图片

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_preview = 正在准备预览…

# Context: application-owned interface text; do not translate paths or product names.
native-could_not_render_this_preview = 无法呈现此预览。

# Context: application-owned interface text; do not translate paths or product names.
native-load_preview = 加载预览

# Context: application-owned interface text; do not translate paths or product names.
native-image_preview = 图片预览

# Context: application-owned interface text; do not translate paths or product names.
native-review_interrupted_tools = 审查中断的工具

# Context: application-owned interface text; do not translate paths or product names.
native-copy_full_input = 复制完整输入

# Context: application-owned interface text; do not translate paths or product names.
native-authorize_retry_after_inspection = 检查后授权重试

# Context: application-owned interface text; do not translate paths or product names.
native-save_inspected_outcome = 保存已检查的结果

# Context: application-owned interface text; do not translate paths or product names.
native-copy_page = 复制页面

# Context: application-owned interface text; do not translate paths or product names.
native-loading_tool_details = 正在加载工具详情…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_read = 重试读取

# Context: application-owned interface text; do not translate paths or product names.
native-continue_in_browser = 在浏览器中继续

# Context: application-owned interface text; do not translate paths or product names.
native-built_in = 内置

# Context: application-owned interface text; do not translate paths or product names.
native-agent_actions = 智能体操作

# Context: application-owned interface text; do not translate paths or product names.
native-open_in_workspace = 在工作区中打开

# Context: application-owned interface text; do not translate paths or product names.
native-web_preview = 网页预览

# Context: application-owned interface text; do not translate paths or product names.
native-loading_page = 正在加载页面…

# Context: application-owned interface text; do not translate paths or product names.
native-delete_permanently = 永久删除

# Context: application-owned interface text; do not translate paths or product names.
native-saved_chats = 已保存的聊天

# Context: application-owned interface text; do not translate paths or product names.
native-no_threads_in_this_project = 此项目中没有线程

# Context: application-owned interface text; do not translate paths or product names.
native-context_window_usage = 上下文窗口用量

# Context: application-owned interface text; do not translate paths or product names.
native-context = 上下文

# Context: application-owned interface text; do not translate paths or product names.
native-window_used = 已用窗口

# Context: application-owned interface text; do not translate paths or product names.
native-preparing = 正在准备…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_selection = 重试选择来源

# Context: application-owned interface text; do not translate paths or product names.
native-clear_selected_source = 清除所选来源

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_list = 重试加载来源列表

# Context: application-owned interface text; do not translate paths or product names.
native-enable_plugin = 启用插件

# Context: application-owned interface text; do not translate paths or product names.
native-back_to_settings = 返回设置

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_preset = 完成提示音预设

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_presets = 完成提示音预设

# Context: application-owned interface text; do not translate paths or product names.
native-return_to_controller = 返回控制端

# Context: application-owned interface text; do not translate paths or product names.
native-forget_paired_access = 忘记配对访问

# Context: application-owned interface text; do not translate paths or product names.
native-waiting = 正在等待…

# Context: application-owned interface text; do not translate paths or product names.
native-copy_url = 复制 URL

# Context: application-owned interface text; do not translate paths or product names.
native-local_stdio = 本地（stdio）

# Context: application-owned interface text; do not translate paths or product names.
native-dismiss_archive_error = 关闭归档错误提示

# Context: application-owned interface text; do not translate paths or product names.
native-reduce_motion = 减少动画

# Context: application-owned interface text; do not translate paths or product names.
native-motion = 动画

# Context: application-owned interface text; do not translate paths or product names.
native-pause_animations_in_background = 在后台暂停动画

# Context: application-owned interface text; do not translate paths or product names.
native-provider_usage = 提供商用量

# Context: application-owned interface text; do not translate paths or product names.
native-no_provider_accounts_yet = 尚无提供商账户

# Context: application-owned interface text; do not translate paths or product names.
native-project_actions = 项目操作

# Context: application-owned interface text; do not translate paths or product names.
native-icon = 图标

# Context: application-owned interface text; do not translate paths or product names.
native-run_on_worktree_creation = 创建工作树时运行

# Context: application-owned interface text; do not translate paths or product names.
native-runs_on_new_worktrees = 在新工作树中运行

# Context: application-owned interface text; do not translate paths or product names.
native-available_in_project_files = 在项目文件中可用

# Context: application-owned interface text; do not translate paths or product names.
native-review_and_import = 审查并导入

# Context: application-owned interface text; do not translate paths or product names.
native-loading_project_actions = 正在加载项目操作…

# Context: application-owned interface text; do not translate paths or product names.
native-account_actions = 账户操作

# Context: application-owned interface text; do not translate paths or product names.
native-restore_draft = 恢复草稿

# Context: application-owned interface text; do not translate paths or product names.
native-provider_update_policy = 提供商更新策略

# Context: application-owned interface text; do not translate paths or product names.
native-open_on_github = 在 GitHub 上打开

# Context: application-owned interface text; do not translate paths or product names.
native-no_checks_reported = 未报告检查结果。

# Context: application-owned interface text; do not translate paths or product names.
native-no_pull_requests_in_this_view = 此视图中没有拉取请求。

# Context: application-owned interface text; do not translate paths or product names.
native-check_host = 检查主机

# Context: application-owned interface text; do not translate paths or product names.
native-checked = 已检查

# Context: application-owned interface text; do not translate paths or product names.
native-install_agent = 安装智能体

# Context: application-owned interface text; do not translate paths or product names.
native-local_synced = 本地（已同步）

# Context: application-owned interface text; do not translate paths or product names.
native-title_model = 标题模型

# Context: application-owned interface text; do not translate paths or product names.
native-follow_thread_agent = 跟随线程智能体

# Context: application-owned interface text; do not translate paths or product names.
native-latest_turn = 最新轮次

# Context: application-owned interface text; do not translate paths or product names.
native-history = 历史记录

# Context: application-owned interface text; do not translate paths or product names.
native-checking_changes = 正在检查更改…

# Context: application-owned interface text; do not translate paths or product names.
native-agent_provider_updates = 智能体提供商更新

# Context: application-owned interface text; do not translate paths or product names.
native-review = 审查

# Context: application-owned interface text; do not translate paths or product names.
native-new_messages_join_the_queue = 新消息将加入队列

# Context: application-owned interface text; do not translate paths or product names.
native-attach_images_or_files = 附加图片或文件

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_connections = 插件与连接

# Context: application-owned interface text; do not translate paths or product names.
native-sessions = 会话

# Context: application-owned interface text; do not translate paths or product names.
native-folder_on_connected_host = 所连接主机上的文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-use_folder = 使用文件夹

# Context: application-owned interface text; do not translate paths or product names.
native-delete_image = 删除镜像

# Context: application-owned interface text; do not translate paths or product names.
native-view_boxd_build_logs = 查看 boxd 构建日志

# Context: application-owned interface text; do not translate paths or product names.
native-no_image_builds_yet = 尚无镜像构建。

# Context: application-owned interface text; do not translate paths or product names.
native-runtime = 运行时

# Context: application-owned interface text; do not translate paths or product names.
native-your_account_plugins_are_available_when_you_sign_in_with_the_same_zuse_account = 使用同一个 { -brand-name } 账户登录后，即可使用账户插件。

# Context: application-owned interface text; do not translate paths or product names.
native-electron_only_preferences_were_preserved_with_the_backup_they_have_not_been_appl_1276c192 = 仅适用于 Electron 的偏好设置已随备份保留，尚未应用为 GPUI 设置。

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_are_backed_up_command_based_electron_plugins_are_not_ye_76dff728 = 本地插件定义已备份。GPUI 尚不支持基于命令的 Electron 插件。

# Context: application-owned interface text; do not translate paths or product names.
native-you_can_retry_an_interrupted_import_without_duplicating_chats = 你可以重试中断的导入，不会产生重复聊天。

# Context: application-owned interface text; do not translate paths or product names.
native-looking_for_electron_data = 正在查找 Electron 数据…

# Context: application-owned interface text; do not translate paths or product names.
native-no_electron_profile_was_detected_on_this_computer = 未在此计算机上检测到 Electron 配置文件。

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_will_be_backed_up_command_based_electron_plugins_are_no_37441bc7 = 将备份本地插件定义。GPUI 尚不支持基于命令的 Electron 插件。

# Context: application-owned interface text; do not translate paths or product names.
native-imported_settings_replace_matching_gpui_preferences_other_gpui_preferences_stay_3e190ea2 = 导入的设置将替换对应的 GPUI 偏好设置，其他 GPUI 偏好设置保持原样。

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_participants_you_can_type_any_username = 没有匹配的参与者。你可以输入任意 @username。

# Context: application-owned interface text; do not translate paths or product names.
native-inspect_the_tool_and_its_effects_before_authorizing_a_retry_saving_a_review_does_e9dcec1f = 授权重试前，请检查工具及其影响。保存审查结果不会执行任何操作。

# Context: application-owned interface text; do not translate paths or product names.
native-no_uncertain_tool_outcomes_remain = 没有结果不确定的工具操作。

# Context: application-owned interface text; do not translate paths or product names.
native-let_agents_inspect_and_interact_with_the_device_in_this_chat = 允许智能体在此聊天中检查设备并与之交互。

# Context: application-owned interface text; do not translate paths or product names.
native-checking_simulator_tools_on_the_chat_s_host = 正在检查聊天主机上的模拟器工具…

# Context: application-owned interface text; do not translate paths or product names.
native-your_app_right_beside_your_chat = 应用就在聊天旁边

# Context: application-owned interface text; do not translate paths or product names.
native-run_an_ios_simulator_or_android_emulator_on_this_chat_s_host = 在此聊天的主机上运行 iOS Simulator 或 Android 模拟器。

# Context: application-owned interface text; do not translate paths or product names.
native-no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh = 未找到设备。请在 Xcode 中创建模拟器，或在 Android Studio 中创建 AVD，然后刷新。

# Context: application-owned interface text; do not translate paths or product names.
native-inline_review_threads_are_unavailable_refresh_or_open_this_pull_request_on_githu_857cf31e = 行内审查讨论不可用。请刷新，或在 GitHub 上打开此拉取请求以查看。

# Context: application-owned interface text; do not translate paths or product names.
native-localhost_opens_on_this_device_open_a_detected_preview_from_a_new_tab_to_reach_y_6c40a9dc = Localhost 会在此设备上打开。请在新标签页中打开检测到的预览，以访问另一台设备。

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_permissions_yet_choose_always_allow_on_an_approval_prompt_to_save_one = 尚无已保存的权限。在审批提示中选择“始终允许”即可保存。

# Context: application-owned interface text; do not translate paths or product names.
native-only_allow_once_is_available_for_this_request = 此请求仅支持“允许一次”。

# Context: application-owned interface text; do not translate paths or product names.
native-large_file_preview_is_truncated_and_read_only = 大文件预览已截断且为只读。

# Context: application-owned interface text; do not translate paths or product names.
native-zuse_finds_light_and_dark_variants_automatically = { -brand-name } 会自动查找浅色和深色变体。

# Context: application-owned interface text; do not translate paths or product names.
native-themes_colors_fonts_and_motion_for_this_app = 此应用的主题、颜色、字体和动画。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_your_system_or_pin_a_light_or_dark_scheme = 跟随系统，或固定使用浅色或深色方案。

# Context: application-owned interface text; do not translate paths or product names.
native-capture_an_app_window_and_attach_it_to_a_chat = 截取应用窗口并附加到聊天。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_new_chats_start = 选择新聊天的启动方式。

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_computer_from_your_phone_a_browser_or_another_computer = 通过手机、浏览器或其他计算机使用此计算机。

# Context: application-owned interface text; do not translate paths or product names.
native-how_the_file_editor_saves_wraps_and_lists_files = 文件编辑器的保存、换行和文件列表方式。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_when_zuse_alerts_you_about_agent_activity = 选择 { -brand-name } 何时提醒你智能体活动。

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_once_to_save_its_configuration = 启动一次中继以保存配置。

# Context: application-owned interface text; do not translate paths or product names.
native-leave_both_fields_blank_to_resume_the_saved_relay = 将两个字段留空以恢复已保存的中继。

# Context: application-owned interface text; do not translate paths or product names.
native-private_token_file_on_this_computer = 此计算机上的私有令牌文件。

# Context: application-owned interface text; do not translate paths or product names.
native-name_threads_with_the_session_agent = 使用会话智能体命名线程

# Context: application-owned interface text; do not translate paths or product names.
native-retry_thread_naming_settings = 重试加载线程命名设置

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_defaults_and_your_personal_app_preferences = 工作区默认设置和个人应用偏好。

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_a_newer_version_of_zuse = 检查 { -brand-name } 是否有新版本。

# Context: application-owned interface text; do not translate paths or product names.
native-updates_itself_from_package_manager = 通过 { $manager } 安装。{ -brand-name } 会自行更新，也可以使用 brew upgrade。

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager = 通过 { $manager } 安装。更新命令：{ $command }

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager_steps = 你通过 { $manager } 安装了 { -brand-name }。请在终端中运行 { $command } 进行更新。新版本可能需要几天才能在那里提供。

# Context: application-owned interface text; do not translate paths or product names.
native-copy_update_command = 复制命令

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on = 检查各提供商的安装、登录和订阅状态。

# Context: application-owned interface text; do not translate paths or product names.
native-only_workspace_administrators_can_manage_these_connections = 只有工作区管理员可以管理这些连接。

# Context: application-owned interface text; do not translate paths or product names.
native-connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat = 连接目录中的工具，让智能体可在任意聊天中使用。

# Context: application-owned interface text; do not translate paths or product names.
native-applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace = 在聊天首次使用插件时应用。现有插件会话保留其工作区。

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat = 插件让智能体可在任意聊天中访问你常用的工具。

# Context: application-owned interface text; do not translate paths or product names.
native-this_workspace_is_on_another_computer = 此工作区位于另一台计算机上

# Context: application-owned interface text; do not translate paths or product names.
native-group_sessions_however_you_like = 按你的喜好分组会话

# Context: application-owned interface text; do not translate paths or product names.
native-choose_a_known_repository_or_enter_a_path_on_the_engine_host = 选择已知仓库，或输入引擎主机上的路径。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_file_preview_editing_is_disabled = 部分文件预览 · 已禁用编辑

# Context: application-owned interface text; do not translate paths or product names.
native-choose_where_new_worktrees_are_created_on_this_computer_existing_threads_keep_th_3906f74d = 选择在此计算机上创建新工作树的位置。现有线程保留其当前文件夹。

# Context: application-owned interface text; do not translate paths or product names.
native-local_storage_for_new_agent_worktrees = 新智能体工作树的本地存储位置。

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_read_or_change_this_computer_s_worktree_location = 重新连接以读取或更改此计算机的工作树位置。

# Context: application-owned interface text; do not translate paths or product names.
native-this_folder_has_more_entries_enter_a_specific_path_to_open_it = 此文件夹还有更多条目。请输入具体路径以打开。

# Context: application-owned interface text; do not translate paths or product names.
native-remove_this_thread_from_the_workspace_this_cannot_be_undone_here_project_files_are_kept = 从工作区移除此线程？此操作无法在此撤销，项目文件会保留。

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_manage_this_thread = 重新连接以管理此线程。

# Context: application-owned interface text; do not translate paths or product names.
native-this_thread_is_no_longer_in_the_workspace = 此线程已不在工作区中。

# Context: application-owned interface text; do not translate paths or product names.
native-saved_variables_will_be_cleared = 将清除已保存的变量。

# Context: application-owned interface text; do not translate paths or product names.
native-detailed_output_is_unavailable_for_this_result = 此结果没有详细输出。

# Context: application-owned interface text; do not translate paths or product names.
native-embedded_pages_are_unavailable_in_this_browser_open_the_url_in_a_new_tab = 此浏览器不支持嵌入页面。请在新标签页中打开 URL。

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_running_project_preview_above_or_enter_a_website_address = 打开上方正在运行的项目预览，或输入网站地址。

# Context: application-owned interface text; do not translate paths or product names.
native-project_proxy_urls_are_local_to_the_execution_computer_use_a_published_url_from_f4d971d6 = 项目代理 URL 仅在执行计算机上可用。请在此浏览器中使用已发布的 URL。

# Context: application-owned interface text; do not translate paths or product names.
native-this_permanently_removes_all_conversations_cloud_files_and_recovery_backups_for_cb2de551 = 这将永久删除此聊天的所有对话、云端文件和恢复备份，无法撤销。

# Context: application-owned interface text; do not translate paths or product names.
native-push_this_branch_first_blank_base_and_repository_use_hosted_defaults = 请先推送此分支。基础分支和仓库留空时使用托管默认值。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_status_actions_are_unavailable = 状态不完整，操作不可用。

# Context: application-owned interface text; do not translate paths or product names.
native-save_local_edits_before_returning_to_your_controller = 返回控制端前，请保存本地编辑。

# Context: application-owned interface text; do not translate paths or product names.
native-this_reloads_the_tab_save_local_drafts_first = 这将重新加载标签页。请先保存本地草稿。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_the_app_animates = 选择应用的动画方式。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_system_motion_preferences_keep_animations_still_or_allow_motion = 跟随系统动画偏好、保持动画静止，或允许动画。

# Context: application-owned interface text; do not translate paths or product names.
native-keep_animations_still_while_the_app_is_out_of_focus = 应用失去焦点时保持动画静止。

# Context: application-owned interface text; do not translate paths or product names.
native-usage_and_plan_information_reported_by_your_signed_in_agents = 已登录智能体报告的用量和套餐信息。

# Context: application-owned interface text; do not translate paths or product names.
native-sign_in_to_an_agent_to_see_its_plan_and_usage_here = 登录智能体后，即可在此查看其套餐和用量。

# Context: application-owned interface text; do not translate paths or product names.
native-save_commands_for_this_project_and_run_them_in_the_selected_thread_s_checkout = 为此项目保存命令，并在所选线程检出的工作目录中运行。

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_thread_in_a_project_to_manage_its_actions = 打开项目中的线程以管理其操作。

# Context: application-owned interface text; do not translate paths or product names.
native-commands_run_only_when_you_choose_run_or_when_enabled_for_new_worktrees = 命令仅在你选择“运行”时执行，或在已启用时为新工作树执行。

# Context: application-owned interface text; do not translate paths or product names.
native-run_this_setup_command_when_a_new_worktree_is_created = 创建新工作树时运行此设置命令。

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_actions_yet_add_a_command_or_import_one_below = 尚无已保存的操作。请在下方添加或导入命令。

# Context: application-owned interface text; do not translate paths or product names.
native-read_only_preview_restore_this_chat_to_continue_working = 只读预览。恢复此聊天以继续工作。

# Context: application-owned interface text; do not translate paths or product names.
native-usage_not_reported_for_this_account = 未报告此账户的用量。

# Context: application-owned interface text; do not translate paths or product names.
native-recovered_drafts_review_chat_and_queue_before_restoring = 已找回的草稿 · 恢复前请检查聊天和队列

# Context: application-owned interface text; do not translate paths or product names.
native-choose_which_agent_and_model_automatically_name_new_threads_on_this_computer = 选择在此计算机上为新线程自动命名的智能体和模型。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_the_thread_s_agent_or_choose_a_specific_model_this_does_not_change_your_chat_model = 跟随线程智能体，或选择特定模型。这不会更改聊天模型。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_snapshot_refresh_to_check_for_more_changes = 快照不完整，请刷新以检查更多更改。

# Context: application-owned interface text; do not translate paths or product names.
native-this_removes_the_saved_cloud_image_and_stops_its_storage_charges_existing_worksp_8658360a = 这会删除已保存的云端镜像并停止收取其存储费用。现有工作区、对话和文件会保留。启动新工作区前请构建另一个镜像。

# Context: application-owned interface text; do not translate paths or product names.
native-undo = 撤销

# Context: application-owned interface text; do not translate paths or product names.
native-redo = 重做

# Context: application-owned interface text; do not translate paths or product names.
native-cut = 剪切

# Context: application-owned interface text; do not translate paths or product names.
native-paste = 粘贴

# Context: application-owned interface text; do not translate paths or product names.
native-select_all = 全选

# Context: application-owned interface text; do not translate paths or product names.
native-hide_zuse = 隐藏 { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-hide_others = 隐藏其他

# Context: application-owned interface text; do not translate paths or product names.
native-show_all = 全部显示

# Context: application-owned interface text; do not translate paths or product names.
native-quit_zuse = 退出 { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-minimize = 最小化

# Context: application-owned interface text; do not translate paths or product names.
native-zoom = 缩放

# Context: application-owned interface text; do not translate paths or product names.
native-close_window = 关闭窗口

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_system = 外观：跟随系统

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_light = 外观：浅色

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_dark = 外观：深色

# Context: application-owned interface text; do not translate paths or product names.
native-services = 服务

# Context: application-owned interface text; do not translate paths or product names.
native-loading_diff = 正在加载差异

# Context: application-owned interface text; do not translate paths or product names.
native-merging = 正在合并

# Context: application-owned interface text; do not translate paths or product names.
native-requirements = 要求

# Context: application-owned interface text; do not translate paths or product names.
native-load_more = 加载更多…

# Context: application-owned interface text; do not translate paths or product names.
native-discard_changes = 放弃更改

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_updates = 检查更新

# Context: application-owned interface text; do not translate paths or product names.
native-usage_appears_after_the_first_response = 首次回复后显示用量。

# Context: application-owned interface text; do not translate paths or product names.
native-agent_access = 智能体访问

# Context: application-owned interface text; do not translate paths or product names.
native-delete_saved_image = 删除已保存的镜像？

# Context: application-owned interface text; do not translate paths or product names.
native-previous_builds = 以前的构建

# Context: application-owned interface text; do not translate paths or product names.
native-light = 浅色

# Context: application-owned interface text; do not translate paths or product names.
native-dark = 深色

# Context: application-owned interface text; do not translate paths or product names.
native-keyboard_shortcuts_for_the_browser_workspace = 浏览器工作区的键盘快捷键。

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e = 检查各提供商的安装、登录和订阅状态。

# Context: application-owned interface text; do not translate paths or product names.
native-your_zuse_account_and_the_tools_shared_across_your_agents = 你的 { -brand-name } 账户和智能体间共享的工具。

# Context: application-owned interface text; do not translate paths or product names.
native-provider_accounts_plans_and_current_usage = 提供商账户、套餐和当前用量。

# Context: application-owned interface text; do not translate paths or product names.
native-read_saved_conversations_or_restore_them_to_your_workspace = 阅读已保存的对话，或将其恢复到工作区。

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces_beta = 云端工作区（测试版）

# Context: application-owned interface text; do not translate paths or product names.
native-no_other_computers_yet = 还没有其他电脑

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces = 云端工作区

# Context: application-owned interface text; do not translate paths or product names.
native-accounts_usage = 账户与用量

# Context: application-owned interface text; do not translate paths or product names.
native-connect_github_and_your_coding_agents_then_keep_work_running_when_this_app_is_closed = 连接 GitHub 和编程智能体，让工作在应用关闭后继续运行。

# Product name remains unchanged in every language.
-brand-name = Zuse

# Label, accessibility name and preview notice belong to the language control.
native-language_settings = { common-language }
    .aria-label = { common-language }
    .description = { common-draftNotice }

# Context: application-owned interface text.
native-partial_changes = 快照不完整，部分更改无法加载。

# Context: application-owned interface text.
native-copy_checkout = 复制检出命令

# Context: application-owned interface text.
native-base_conflicts = GitHub 报告与基础分支存在冲突。

# Context: application-owned interface text.
native-forked_from = 分叉自

# Context: application-owned interface text.
native-up = 上一级

# Context: application-owned interface text.
native-drop_to_mention = 拖放以提及

# Context: application-owned interface text.
native-in_home = 主目录中

# Context: application-owned interface text.
native-current = 当前

# Context: application-owned interface text.
native-agent_options = 智能体选项

# Context: new-chat landing screen and local account status.
native-what_build_today = 今天想构建什么？

# Context: new-chat landing screen and local account status.
native-what_build_in = 想在 { $name } 中构建什么？

# Context: new-chat landing screen and local account status.
native-start_conversation_shortcut = 按 Cmd/Ctrl N 开始对话

# Context: new-chat landing screen and local account status.
native-archived_threads = 已归档线程

# Context: new-chat landing screen and local account status.
native-no_matching_threads = 没有匹配的线程

# Context: new-chat landing screen and local account status.
native-try_title_project_branch = 尝试搜索标题、项目或分支

# Context: new-chat landing screen and local account status.
native-composer_placeholder = 做任何事…

# Context: new-chat landing screen and local account status.
native-agent_default = 智能体默认值

# Context: new-chat landing screen and local account status.
native-reconnecting = 正在重新连接引擎…

# Context: new-chat landing screen and local account status.
native-loading_account = 正在加载账户…

# Context: new-chat landing screen and local account status.
native-account_unavailable = 账户不可用

# Context: new-chat landing screen and local account status.
native-reconnect_account = 重新连接此计算机以加载已保存的账户会话。

# Context: new-chat landing screen and local account status.
native-local_workspace = 本地工作区

# Context: new-chat landing screen and local account status.
native-no_messages_archived = 此归档聊天中没有消息。

# Labels for conversation and composer keyboard commands.
native-shortcut_previous_message = 上一条已发送消息
native-shortcut_next_message = 下一条已发送消息
native-shortcut_queue_message = 将消息加入队列
native-shortcut_delete_line_start = 删除到行首
native-shortcut_delete_line_end = 删除到行尾
native-shortcut_delete_word = 删除前一个词
native-shortcut_stop_agent = 停止智能体（按两次）
native-shortcut_show_shortcuts = 键盘快捷键
native-shortcut_sensitive_text = 显示或隐藏敏感文本
native-shortcut_find_in_chat = 在聊天中查找
native-shortcut_model_picker = 打开模型选择器
native-shortcut_reasoning = 切换推理强度
native-shortcut_fast_mode = 切换快速模式
native-shortcut_tool_details = 展开或折叠工具详情
native-shortcut_task_list = 切换任务列表
native-shortcut_stop_background = 停止后台任务
native-shortcut_yank = 粘贴已删除的文本
native-shortcut_yank_pop = 循环切换已删除的文本
native-shortcut_stash = 暂存草稿
native-shortcut_history = 搜索已发送消息

# Context: composer add menu and plan mode toggle.
native-composer_add_to_message = 添加到消息

# Context: composer add menu and plan mode toggle.
native-composer_attach_images = 附加图片

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_description = 检查并提出方案，不修改文件。

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_unavailable = 此智能体不可用

# Context: composer add menu and plan mode toggle.
native-composer_plan_chip = 计划

# Context: composer add menu and plan mode toggle.
native-composer_cloud_plan_unavailable = 云端启动不支持计划模式。请在开始前将其关闭。

# Draft English fallback; translation pending review.
# Context: pull request watch switch that lets the chat fix failing checks, review comments and merge conflicts.
native-pr_watch_auto_fix = Auto-fix CI and reviews

# Context: the same switch once all repairs are used; turning it on grants a fresh budget.
native-pr_watch_restart_auto_fix = Restart auto-fix

# Context: CI repairs already made out of the allowed number, beside the auto-fix switch.
# $used (number): repairs made. $limit (number): repairs allowed.
native-pr_watch_repairs_used = { $used } of { $limit } used

# Context: tooltip for the auto-fix switch.
native-pr_watch_auto_fix_help = Let this chat fix failing CI, review comments and merge conflicts, up to five times per PR, committing and pushing normally. It never force-pushes, merges or replies on the PR. On by default for PRs this chat opens. Restarting grants a fresh budget after you review earlier follow-ups.

# Draft English fallback; translation pending review.
# Context: Settings > General, release channel explanation. Track changes do not downgrade local data.
native-release_channel_description = Stable receives tested releases. Preview receives early builds. Switching channels waits for a newer version; your sessions stay in place.

# Context: "What's new" card and dialog heading. Keep the product name. $version (string): release version, e.g. 0.26.1.
native-whats_new_title = Zuse { $version }

# Context: "What's new" dialog, counts of changes in the release by kind. $added, $changed, $fixed (number).
native-whats_new_summary = 新增 { $added } · 改进 { $changed } · 修复 { $fixed }

# Context: "What's new" dialog primary button; closes it and hides the sidebar card for this version.
native-whats_new_got_it = 知道了

# Context: "What's new" dialog footer link to the website changelog with every release.
native-whats_new_all_releases = 所有版本

# Context: "What's new" dialog footer button; opens this release's full notes on the website changelog.
native-whats_new_full_release = 完整发布说明

# Context: "What's new" dialog footer, shows the next newer release.
native-whats_new_next = 下一个

# Context: "What's new" dialog footer, accessible label for the button showing the previous (older) release.
native-whats_new_previous = 上一个

# Context: "What's new" dialog, link to the rest of a release's notes. $count (number): changes not listed.
native-whats_new_more_plural =
    { $count ->
        [one] 还有 1 项更改
       *[other] 还有 { $count } 项更改
    }

# Context: tooltip on the close button of the sidebar "What's new" card.
native-whats_new_dismiss = 关闭

# Context: accessible label of the sidebar "What's new" card. $version (string): release version.
native-whats_new_open = 查看 Zuse { $version } 的新功能

# Context: app menu item under "Check for Updates", opens the release notes dialog for this version.
native-whats_new_menu = 新功能





# Context: composer tray, Background work row: running subagents. $count (number).
native-background_work_agents_plural =
    { $count ->
        [one] 1 个智能体
       *[other] { $count } 个智能体
    }

# Context: composer tray, Background work row: running background processes. $count (number).
native-background_work_tasks_plural =
    { $count ->
        [one] 1 个任务
       *[other] { $count } 个任务
    }

# Context: composer tray, accessible label of the Background work row while collapsed.
native-background_work_expand = 显示后台工作

# Context: composer tray, accessible label of the Background work row while expanded.
native-background_work_collapse = 隐藏后台工作

# Context: composer tray, accessible label of a running subagent row; opens its transcript.
native-background_work_open_agent = 打开智能体

# Context: composer, caption under an attached context card's title (for example a pull request under review).
native-context_for_message = 此消息的上下文

# Context: Settings, Storage: line under the page title.
native-storage_description = 查看 Zuse 在这台电脑上保存的内容，并移除不需要的部分。

# Context: Settings, Storage: heading over what Zuse keeps on disk. $size (string): total, e.g. 9.2 GB.
native-storage_used = Zuse 已使用 { $size }

# Context: Settings, Storage: under the heading. $size (string): free space on the disk.
native-storage_free = 此磁盘可用 { $size }

# Context: Settings, Storage: under the Worktrees row.
native-storage_worktrees_detail = 未归档聊天的文件夹

# Context: Settings, Storage: row for files saved from archived chats.
native-storage_archives = 已归档文件

# Context: Settings, Storage: under that row.
native-storage_archives_detail = 从已归档聊天中保存的、不在 Git 中的文件

# Context: Settings, Storage: row for the saved starting point of each chat's latest turn.
native-storage_turns = 最近更改

# Context: Settings, Storage: under that row.
native-storage_turns_detail = 每个聊天最近一轮开始时的状态，用于查看更改

# Context: Settings, Storage: row for the conversations themselves.
native-storage_chats = 聊天

# Context: Settings, Storage: under that row.
native-storage_chats_detail = 消息和聊天记录

# Context: Settings, Storage: heading of the automatic cleanup card.
native-storage_cleanup = 自动清理

# Context: Settings, Storage: label of the age menu.
native-storage_limit = 移除已归档聊天中的大文件

# Context: Settings, Storage: under the age menu's label.
native-storage_limit_detail = 聊天、代码和小文件会保留。仓库副本和数据库只能由你移除。

# Context: Settings, Storage: age menu, off.
native-storage_never = 从不

# Context: Settings, Storage: age menu. $count (number): days after the chat was archived.
native-storage_days_plural =
    { $count ->
       *[other] { $count } 天后
    }

# Context: Settings, Storage: heading over the list of archives with large files.
native-storage_large = 已归档聊天中的大文件

# Context: Settings, Storage: under that heading.
native-storage_large_detail = 除非你将其移除，否则恢复聊天时会一并恢复。

# Context: Settings, Storage: shown instead of the list.
native-storage_empty = 已归档聊天中没有大文件。

# Context: Settings, Storage: title of an archive whose chat is not known.
native-storage_unknown = 未知聊天

# Context: Settings, Storage: button removing every listed large file.
native-storage_remove_all = 全部移除

# Context: Settings, Storage: button removing one file, or an archive's files.
native-storage_remove = 移除

# Context: Settings, Storage: button showing more archives.
native-storage_show_more = 显示更多

# Context: Settings, Storage: dialog title. $size (string): what will be freed.
native-storage_confirm = 移除 { $size } 的文件？

# Context: Settings, Storage: dialog text.
native-storage_confirm_body = 这些文件无法恢复。聊天、代码和小文件会保留。

# Context: Settings, Storage: dialog warning for repository copies and databases.
native-storage_confirm_work = 其中可能有未保存在其他位置的工作。

# Context: Settings, Storage: dialog title when choosing an age limit.
native-storage_confirm_limit = 自动移除大文件？

# Context: Settings, Storage: dialog text. $size (string): what is removed right away.
native-storage_confirm_limit_now = 现在将移除 { $size }，之后归档达到此时间时会继续移除。移除的文件无法恢复。聊天、代码和小文件会保留。

# Context: menu of Zuse's icon in the macOS menu bar or the Windows or Linux tray.
# Heading over the chats and Interns waiting for the user's answer or approval.
native-tray_needs_you = 等待你处理

# Context: tray menu, heading over the chats whose agent is running.
native-tray_working = 工作中

# Context: tray menu, heading over the chats used last.
native-tray_recent = 最近

# Context: tray menu, last row under a heading, opens Zuse. $count (number): chats left out.
native-tray_more_plural =
    { $count ->
        [one] 还有 1 个…
       *[other] 还有 { $count } 个…
    }

# Context: tray menu, a chat that has no title yet.
native-tray_untitled_chat = 未命名聊天

# Context: tray menu, captures the window in front and adds it to a chat.
native-tray_capture_appshot = 拍摄应用截图…

# Context: tray menu while Appshots are turned off, opens their settings.
native-tray_set_up_appshots = 设置应用截图…

# Context: tray menu, shows Zuse's window.
native-tray_open_zuse = 打开 { -brand-name }

# Context: notification shown once, when the last window closes and Zuse stays in the tray.
native-tray_still_running = { -brand-name } 仍在运行

# Context: text of the same notification.
native-tray_still_running_body = 智能体会继续工作。可从托盘图标打开或退出 { -brand-name }。

# Context: Settings, Storage: kind of file, an application.
native-storage_app = 应用

# Context: Settings, Storage: kind of file.
native-storage_installer = 安装程序

# Context: Settings, Storage: kind of file.
native-storage_test_results = 测试结果

# Context: Settings, Storage: kind of file, a code library bundle.
native-storage_framework = 框架

# Context: Settings, Storage: kind of file, such as a zip.
native-storage_compressed = 压缩文件

# Context: Settings, Storage: kind of folder, a Git repository.
native-storage_repository = 仓库副本

# Context: Settings, Storage: kind of file.
native-storage_database = 数据库

# Context: Settings, Storage: kind of file, anything else.
native-storage_file = 文件

# Context: Settings, Storage: while sizes are read.
native-storage_measuring = 正在计算…

# Context: Settings, Storage: the selected computer runs an older version.
native-storage_outdated = 请更新这台电脑上的 Zuse 以查看其存储。

# Context: Settings, General: switch that covers sensitive text on screen.
native-hide_sensitive_text = 隐藏敏感文本

# Context: Settings, General: under that switch.
native-hide_sensitive_text_detail = 在共享或录制屏幕时遮住密钥、密码、邮箱和 IP 地址以及金额。复制和发送仍使用真实文本。

# Context: tooltip of the button in the window's corner while that switch is on. It turns the switch off.
native-show_sensitive_text = 显示敏感文本

# Context: in the middle of a window that is covered as a whole while that switch is on, above the button that turns the switch off.
native-window_covered = 隐藏敏感文本期间，此窗口会被遮住。

native-compact_idle_group = 长聊天

native-compact_idle = 压缩较长的 Claude 聊天

native-compact_idle_detail = 隔一段时间后，Claude 需要重新读取长聊天，速度慢，也会用掉更多套餐额度。压缩会用摘要代替聊天内容，这也会用掉一些套餐额度。

native-compact_idle_on_return = 返回时

native-compact_idle_before_expiry = 缓存过期前

native-compact_idle_never = 从不

native-compact_idle_on_return_detail = 当 Claude 不再缓存该聊天时，消息框中会出现“压缩”按钮。

native-compact_idle_before_expiry_detail = Zuse 会在缓存即将过期时压缩空闲的聊天。使用订阅时约为最后一轮后一小时，使用 API 密钥时为五分钟。

native-compact_offer = 压缩

native-compact_confirm = 压缩此聊天？

native-compact_confirm_detail = Claude 已不再缓存它，下一条消息会重新读取全部内容。压缩后 Claude 只保留摘要，并会使用一些套餐额度。你的消息仍会留在这里。

native-keep_awake_group = 睡眠

native-keep_awake = 让这台电脑保持唤醒

native-keep_awake_detail = 聊天工作时阻止电脑睡眠。屏幕仍可关闭。合上盖子或选择睡眠时，电脑仍会睡眠。

native-keep_awake_plugged_in = 接通电源时

native-keep_awake_always = 始终

native-keep_awake_never = 从不

native-keep_awake_for_chat = 因“{ $chat }”保持唤醒

native-keep_awake_for_chats_plural =
    { $count ->
       *[other] 因 { $count } 个聊天保持唤醒
    }

native-keep_awake_elsewhere = 因另一个工作区中的聊天保持唤醒

native-keep_awake_on_battery = 有聊天正在工作，但这台电脑正在使用电池，可能会睡眠。

native-keep_awake_no_login_session = 此处不可用。Linux 仅在登录会话中提供此功能，而 Zuse 在没有会话的情况下运行。

native-keep_awake_unsupported = 此处不可用。这台电脑的系统不提供此功能。

native-keep_awake_this_computer = 正在让这台电脑保持唤醒

native-keep_awake_computer = 正在让 { $computer } 保持唤醒

native-keep_awake_computers_plural =
    { $count ->
       *[other] 正在让 { $count } 台电脑保持唤醒
    }

native-keep_awake_when = 保持唤醒

native-keep_awake_when_detail = 聊天工作时不会睡眠。合上盖子仍会睡眠。

native-keep_awake_also_on_battery = 使用电池时也保持

native-keep_awake_also_on_battery_detail = 未接通电源时也不睡眠，更耗电。

native-keep_awake_can_sleep = 这台电脑现在可以睡眠

native-keep_awake_computer_can_sleep = { $computer } 现在可以睡眠

# Context: Approval card, a short button next to "Allow once": allow it for the whole chat.
native-permission_this_chat = 此聊天

# Context: Approval card, a short button next to "Allow once": allow it in the whole project from now on.
native-permission_always = 始终允许

# Context: Approval card, tooltip of the picker; quotes the two buttons.
native-permission_scope_tip = “此聊天”和“始终允许”的范围

# Context: Chat, an MCP server's view: button that agrees to what an MCP server's view asks.
native-mcp_app_allow = 允许

# Context: Chat, an MCP server's view: button that agrees, and to the same tool again while this view is open.
native-mcp_app_always = 在此始终允许

# Context: Chat, an MCP server's view: button that refuses what an MCP server's view asks.
native-mcp_app_deny = 不允许

# Context: Chat, an MCP server's view: question above the tool's arguments. $tool is the tool's name, $server the MCP server's.
native-mcp_app_run_tool = 允许此视图在 { $server } 上运行“{ $tool }”吗？

# Context: Chat, an MCP server's view: question above a web address.
native-mcp_app_open_link = 打开此链接？

# Context: Chat, an MCP server's view: question above the message. $server is the MCP server's name.
native-mcp_app_send_message = 将来自 { $server } 的这条消息发送到聊天？

# Context: Chat, an MCP server's view: question above a file name.
native-mcp_app_save_file = 保存此文件？

# Context: Chat, an MCP server's view: button.
native-mcp_app_full_screen = 全屏

# Context: Chat, an MCP server's view: button.
native-mcp_app_exit_full_screen = 退出全屏

# Context: Chat, an MCP server's view: chip: the view can no longer reach its server.
native-mcp_app_ended = 未连接

# Context: Chat, an MCP server's view: tooltip of the chip.
native-mcp_app_ended_detail = 代理的会话已结束。这是最后的结果。

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_loading = 正在加载视图…

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_waiting = 正在等待连接…

# Context: Chat, an MCP server's view: in place of the view, when the tool had no plain result.
native-mcp_app_failed = 无法显示此视图。

# Context: Chat, an MCP server's view: above the tool's plain result.
native-mcp_app_failed_result = 无法显示此视图。以下是工具的结果。

# Context: Chat, an MCP server's view: button that loads the view again.
native-mcp_app_retry = 重试
# Context: Shown on an agent's question when its answer could not leave: the chat's computer is not connected. The answer is kept.
native-question_not_connected = 未连接，你的回答未发送。

# Context: Prompt links. Notice: an opened prompt link carries no text.
native-prompt_link_no_prompt = 该链接中没有提示词。

# Context: Prompt links. Notice: an opened prompt link's text is over the limit.
native-prompt_link_too_long = 该链接的提示词超过 8,000 个字符。

# Context: Prompt links. Notice: every character of an opened prompt link was invisible.
native-prompt_link_only_hidden = 该链接的提示词没有可见文本。

# Context: Prompt links. Notice: an opened prompt link's repository isn't an address.
native-prompt_link_bad_repository = 无法读取该链接中的仓库。

# Context: Prompt links. Notice: the new chat for a prompt link couldn't open.
native-prompt_link_no_chat = 无法为该链接打开新聊天。

# Context: Prompt links. Button on a message you sent: copies a link that opens Zuse with this message written.
native-prompt_link_copy = 复制提示词链接

# Context: Prompt links. Notice after copying a prompt link.
native-prompt_link_copied = 已复制提示词链接

# Context: Prompt links. Notice after copying a prompt link of a message that also has attachments.
native-prompt_link_copied_text = 已复制链接，不含附件和备注

# Context: Prompt links. Notice: the text can't be a prompt link.
native-prompt_link_copy_too_long = 超过 8,000 个字符，无法放入链接。

# Context: Prompt links. Notice: nothing visible to put in a prompt link.
native-prompt_link_copy_empty = 没有可放入链接的文本。

# Context: Prompt links. Dialog title: a prompt from a link, shown before it becomes a draft.
native-prompt_link_review_title = 请先查看此提示词

# Context: Prompt links. Dialog text under "Check this prompt first".
native-prompt_link_review_body = 它来自一个链接。在你发送之前，不会发送任何内容。

# Context: Prompt links. Dialog title: a prompt link opened while the new chat already has a draft.
native-prompt_link_draft_title = 你有一份未发送的草稿

# Context: Prompt links. Dialog text under "You have an unsent draft".
native-prompt_link_draft_body = 将此链接的提示词添加到下方，或替换其文本。

# Context: Prompt links. Dialog warning. $count (number): characters removed from the prompt.
native-prompt_link_hidden_plural =
    { $count ->
        [one] 已移除 1 个不可见字符。
       *[other] 已移除 { $count } 个不可见字符。
    }

# Context: Prompt links. Dialog warning: the prompt has long web addresses.
native-prompt_link_addresses = 消息框会缩短网址。这里显示完整网址。

# Context: Prompt links. Dialog button: put the prompt below the draft.
native-prompt_link_add = 添加到草稿

# Context: Prompt links. Dialog button: put the prompt in place of the draft's text.
native-prompt_link_replace = 替换文本

# Context: Prompt links. Dialog button: write the prompt into a new chat.
native-prompt_link_use = 使用提示词

# Context: Prompt links. Notice. $name (text): the agent or model a prompt link asked for.
native-prompt_link_unavailable = { $name } 不可用，使用默认设置

# Context: Settings, Voice: page subtitle.
native-dictation_about = 用说话代替打字。

# Context: Settings, Voice: label of the choice of who turns speech into text.
native-dictation_listener = 转写方式

# Context: A choice under "Transcribe with": the speech recognition built into macOS.
native-dictation_system = Apple 语音识别

# Context: Under "Apple speech recognition".
native-dictation_system_note = 音频只留在这台 Mac 上。

# Context: A choice under "Transcribe with": Zuse’s own speech model.
native-dictation_local = 这台电脑

# Context: Under "This computer".
native-dictation_local_note = 速度快，支持 14 种语言。音频只留在这台电脑上。

# Context: A choice under "Transcribe with": a slower speech model that knows about 100 languages.
native-dictation_multilingual = 这台电脑，更多语言

# Context: Under "This computer, more languages".
native-dictation_multilingual_note = 速度较慢，支持约 100 种语言。音频只留在这台电脑上。

# Context: Under the choice "Codex".
native-dictation_codex_note = 使用你的 Codex 登录将音频发送给 OpenAI。

# Context: Settings, Voice: Codex was chosen but nobody is signed in to it on this computer.
native-dictation_codex_missing = 请在“智能体”中登录 Codex 后使用。

# Context: Settings, Voice: row about the downloaded speech model.
native-dictation_model = 语音模型

# Context: Settings, Voice: how large the downloaded speech model is.
native-dictation_model_size = 占用这台电脑 { $size }

# Context: Settings, Voice: the speech model has to be downloaded before dictating.
native-dictation_model_missing = 只需下载一次，之后可离线使用。

# Context: Card above the microphone before the first dictation.
native-dictation_setup_title = 在这台电脑上听写

# Context: Card above the microphone before the first dictation.
native-dictation_setup_body = 下载一次后即可离线使用。你说的话只留在这台电脑上。

# Context: Button that downloads the speech model.
native-dictation_download = 下载 { $size }

# Context: Button that lets macOS download its own speech model.
native-dictation_download_system = 下载

# Context: Button that opens the other ways to dictate in Settings.
native-dictation_other = 其他选项

# Context: While the speech model downloads.
native-dictation_downloading = 正在下载语音模型

# Context: While macOS downloads its own speech model and gives no size.
native-dictation_downloading_note = 可能需要几分钟。

# Context: How much of the speech model has arrived, such as "120 MB of 335 MB".
native-dictation_progress = { $received } / { $total }

# Context: The download arrived and its checksum is compared.
native-dictation_checking = 正在检查下载内容…

# Context: Heading of the card above the microphone once the speech model is there.
native-dictation_ready_title = 可以开始听写

# Context: The speech model is ready and the card above the microphone is still open.
native-dictation_ready = 按一下麦克风，然后说话。

# Context: The card above the microphone when the person had turned dictation off.
native-dictation_off = 听写已关闭

# Context: Under "Dictation is off".
native-dictation_off_body = 开启后可以用说话代替打字。

# Context: Button that turns dictation on again.
native-dictation_turn_on = 开启

# Context: Heading of the card above the microphone when the speech model could not be downloaded.
native-dictation_failed_title = 下载未完成

# Context: The speech model download failed.
native-dictation_problem_connection = 请检查网络连接后重试。

# Context: The speech model download failed.
native-dictation_problem_disk = 磁盘空间不足。

# Context: The speech model download failed its checksum.
native-dictation_problem_checksum = 文件已损坏，请重新下载。

# Context: The speech model download failed.
native-dictation_problem_other = 无法保存语音模型，请重试。

# Context: Heading of the card above the microphone on a computer that can't run the speech model.
native-dictation_none_title = 使用 Codex 听写

# Context: Nothing on this computer can turn speech into text.
native-dictation_none = 这台电脑无法运行语音模型。请改为在“智能体”中登录 Codex。

# Context: Heading of the card above the microphone when this computer's Zuse is too old.
native-dictation_outdated_title = Zuse 需要更新

# Context: The app is newer than the Zuse running on this computer.
native-dictation_outdated = 更新这台电脑上的 Zuse，即可无需账号听写。

# Context: Settings, Voice: how the microphone in the message box works.
native-dictation_how = 按一下消息框中的麦克风，然后说话。再按一下即可添加文字，也可以按住说话。

# Context: Settings, Voice: below the name of the dictation shortcut.
native-dictation_shortcut = 按一下开始，再按一下停止，也可以按住说话。

# Context: Settings, Voice: title above the person's own list of words.
native-dictation_words = 你的词语

# Context: Settings, Voice: what the list of words is for.
native-dictation_words_about = 听写时应写对的名称和术语。读音相同的词也会更正。

# Context: Settings, Voice: placeholder for a new word. Tokio is a programming library; keep it.
native-dictation_word_write = 添加词语，例如 Tokio

# Context: Settings, Voice: placeholder for what dictation writes instead of the word.
native-dictation_word_heard = 听成（可选）

# Context: Settings, Voice: label of the button that removes a word from the list.
native-dictation_word_remove = 移除 { $word }

# Context: Stands in for the computer’s name, in the middle of a sentence.
native-dictation_your_computer = 你的电脑

# Context: Web, Settings, Voice: where dictated audio goes.
native-dictation_web_note = 音频只会发送到{ $computer }。

# Context: Web, Settings, Voice: under the choice named after the computer.
native-dictation_web_local_note = 速度快，支持 14 种语言。音频只会发送到{ $computer }。

# Context: Web: a slower speech model on the named computer.
native-dictation_web_multilingual = { $computer }，更多语言

# Context: Web, Settings, Voice: under the slower model.
native-dictation_web_multilingual_note = 速度较慢，支持约 100 种语言。音频只会发送到{ $computer }。

# Context: Web, Settings, Voice: under the choice "Codex".
native-dictation_web_codex_note = { $computer }会使用其 Codex 登录将音频发送给 OpenAI。

# Context: Web: title of the card above the microphone before the first dictation.
native-dictation_web_setup_title = 用{ $computer }听写

# Context: Web: card above the microphone before the first dictation.
native-dictation_web_setup = 下载一次后即可离线使用。音频只会发送到{ $computer }。

# Context: Web: the speech model is ready and the card above the microphone is still open.
native-dictation_web_ready = 选择麦克风后说话。

# Context: Web: the browser app is newer than the Zuse on the computer.
native-dictation_web_outdated = 更新{ $computer }上的 Zuse，即可在此听写。

# Context: Web: nothing on the computer can turn speech into text.
native-dictation_web_none = { $computer }无法运行语音模型。在那里登录 Codex 后即可听写。

# Context: Web, Settings, Voice: how large the downloaded speech model is.
native-dictation_web_model_size = 占用{ $computer } { $size }

# Context: Web, Settings, Voice: how the microphone works.
native-dictation_web_how = 选择消息框中的麦克风并说话。再次选择即可将文字添加到消息中。

# Context: The microphone button at rest.
native-dictation_start = 听写

# Context: Web: the browser opens the microphone.
native-dictation_web_opening = 正在打开麦克风…

# Context: The microphone button while listening.
native-dictation_stop = 停止并添加文字

# Context: Web: the microphone button while the computer transcribes.
native-dictation_web_cancel = 正在转写。选择即可取消。

# Context: Web: the recording had no words.
native-dictation_web_no_speech = 没有听到语音。

# Context: Web: the person or browser refused the microphone.
native-dictation_web_denied = 请在浏览器中允许此网站使用麦克风，然后重试。

# Context: Web: the device has no microphone.
native-dictation_web_no_microphone = 未找到麦克风。

# Context: Web: the microphone could not be opened.
native-dictation_web_microphone_failed = 麦克风未能打开，请重试。

# Context: Web: the page was opened over plain HTTP.
native-dictation_web_insecure = 浏览器仅在通过 HTTPS 或在该电脑本机上打开时才会共享麦克风。

# Context: Web: the transcription failed without a reason.
native-dictation_web_failed = 听写未成功。你的消息没有变化。

# Context: Settings switch: underline misspelled words in the message composer.
native-spelling_check = 检查拼写

# Context: Settings: what the spelling switch does on desktop.
native-spelling_check_detail = 为消息中拼写错误的英文单词加下划线。右键点击可查看建议。代码、路径和命令不受影响。

# Context: Settings switch: fix typos while typing.
native-spelling_auto_correct = 自动更正

# Context: Settings: what the auto-correct switch does on desktop.
native-spelling_auto_correct_detail = 输入完一个单词后，修正常见的英文拼写错误。撤销可恢复你输入的内容。

# Context: Settings: the person's own dictionary.
native-spelling_words = 你添加的单词

# Context: Settings: what being in the person's own dictionary means.
native-spelling_words_detail = 不会加下划线，也不会更正。

# Context: Right-click menu of a misspelled word: accept it from now on.
native-spelling_add_word = 添加到词典

# Context: Right-click menu of a misspelled word nothing is close to.
native-spelling_no_suggestions = 没有建议

# Context: Web settings: the browser itself checks the spelling.
native-spelling_check_web_detail = 让浏览器为消息中拼写错误的单词加下划线。

# Context: Web settings: the browser or touch keyboard itself corrects.
native-spelling_auto_correct_web_detail = 让浏览器或键盘修正消息中的输入错误。

# Context: Settings, before the dictionary is downloaded: what spelling does and that it needs a download, offered by the button beside it.
native-spelling_install_detail = 为消息中拼写错误的英文单词加下划线并修正输入错误。需要下载词典。消息只在这台电脑上检查。

# Context: Settings: the spelling dictionary is being downloaded.
native-spelling_downloading = 正在下载词典…

# Context: Settings: saving the downloaded spelling dictionary failed.
native-spelling_download_failed = 无法保存词典，请重试。

# Context: Settings: the downloaded dictionary, with a button to remove it.
native-spelling_dictionary = 英语词典

# Context: Settings: the space the dictionary takes, such as 1 MB, and where checking happens.
native-spelling_dictionary_detail = 占用 { $size }。消息只在这台电脑上检查。
