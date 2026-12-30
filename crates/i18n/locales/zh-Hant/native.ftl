# Rust app additions. Draft translations; native-speaker screen review is pending.

# Context: application-owned interface text; do not translate paths or product names.
native-about_zuse = 關於 { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-app_updates = 應用程式更新

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests = 提取要求

# Context: application-owned interface text; do not translate paths or product names.
native-all_pull_requests = 所有提取要求

# Context: application-owned interface text; do not translate paths or product names.
native-open_repository = 開啟存放庫

# Context: application-owned interface text; do not translate paths or product names.
native-this_device = 此裝置

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_pull_requests = 重新整理提取要求

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests_to_show = 要顯示的提取要求

# Context: application-owned interface text; do not translate paths or product names.
native-loading_pull_requests = 正在載入提取要求

# Context: application-owned interface text; do not translate paths or product names.
native-clear_search = 清除搜尋

# Context: application-owned interface text; do not translate paths or product names.
native-add_comment = 新增留言

# Context: application-owned interface text; do not translate paths or product names.
native-posting_comment = 正在發佈留言

# Context: application-owned interface text; do not translate paths or product names.
native-choose_folder = 選擇資料夾…

# Context: application-owned interface text; do not translate paths or product names.
native-no_repository_selected = 未選取存放庫

# Context: application-owned interface text; do not translate paths or product names.
native-loading_history = 正在載入歷程記錄…

# Context: application-owned interface text; do not translate paths or product names.
native-finding_a_checkout = 正在尋找簽出的工作目錄…

# Context: application-owned interface text; do not translate paths or product names.
native-add_project_on_this_device = 在此裝置上新增專案

# Context: application-owned interface text; do not translate paths or product names.
native-set_up_dictation = 設定聽寫

# Context: application-owned interface text; do not translate paths or product names.
native-none = 無

# Context: application-owned interface text; do not translate paths or product names.
native-settings_sections = 設定分類

# Context: application-owned interface text; do not translate paths or product names.
native-drop_here_to_unpin = 拖曳至此處取消釘選

# Context: application-owned interface text; do not translate paths or product names.
native-later = 稍後

# Context: application-owned interface text; do not translate paths or product names.
native-start_fresh = 重新開始

# Context: application-owned interface text; do not translate paths or product names.
native-fork_chat = 分叉聊天

# Context: transcript, tooltip of the pencil under a message you sent: the chat goes back to before it, and its text returns to the message box.
native-edit_from_here = 從這裡編輯

# Context: dialog title before going back to an earlier message.
native-rewind_title = 從這裡編輯？

# Context: same dialog.
native-rewind_body = 聊天和代理程式會回到這則訊息之前。在傳送新內容之前，你可以復原。

# Context: same dialog, when the agent is working.
native-rewind_stops_work = 代理程式仍在工作，它會停止。

# Context: same dialog, heading of a list of files. $count (number).
native-rewind_files_changed_plural =
    { $count ->
        [one] 此後有 1 個檔案變更
       *[other] 此後有 { $count } 個檔案變更
    }

# Context: same dialog, last line of that list. $count (number): files not named.
native-rewind_more_files_plural =
    { $count ->
        [one] 還有 1 個
       *[other] 還有 { $count } 個
    }

# Context: same dialog, under the list of files.
native-rewind_files_note = 還原檔案也會撤銷你自己的編輯。提交、推送以及此資料夾之外的內容會保留。

# Context: same dialog, button: go back and leave the files as they are now.
native-rewind_keep_files = 保留檔案

# Context: same dialog, button: go back and return the files to how they were before the message.
native-rewind_put_back = 還原檔案

# Context: same dialog, button when files stay as they are.
native-rewind_go_back = 返回

# Context: same dialog, why files can't be put back.
native-rewind_files_no_worktree = 你的檔案保持現狀。Zuse 只能在工作樹中還原檔案。

# Context: same dialog, why files can't be put back.
native-rewind_files_shared = 另一個聊天正在使用此工作樹，因此你的檔案保持現狀。

# Context: same dialog, why files can't be put back. A Git merge or rebase stopped at conflicts.
native-rewind_files_conflicts = 合併或重定基底尚未完成，因此你的檔案保持現狀。

# Context: same dialog, why files can't be put back.
native-rewind_files_no_copy = 你的檔案保持現狀。Zuse 沒有這則訊息之前的檔案副本。

# Context: composer tray, next to Undo. $count (number): sent messages removed from the chat.
native-rewind_went_back_plural =
    { $count ->
        [one] 已返回 1 則訊息
       *[other] 已返回 { $count } 則訊息
    }

# Context: composer tray, after "Went back 1 message": the files were put back as well.
native-rewind_files_too = 檔案也已還原

# Context: notice after going back or undoing it. $names (string): file paths.
native-rewind_files_left = 保持不變：{ $names }

# Context: notice when an agent chat could not go back to an earlier message. $error (string): why.
native-rewind_failed = 無法返回：{ $error }

# Context: notice when going back could not be undone. $error (string): why.
native-rewind_undo_failed = 無法復原：{ $error }

# Context: application-owned interface text; do not translate paths or product names.
native-preview_generated_image = 預覽產生的圖片

# Context: application-owned interface text; do not translate paths or product names.
native-loading_generated_image = 正在載入產生的圖片…

# Context: application-owned interface text; do not translate paths or product names.
native-generated_image_unavailable = 產生的圖片無法使用

# Context: application-owned interface text; do not translate paths or product names.
native-loading_saved_conversation = 正在載入已儲存的對話…

# Context: application-owned interface text; do not translate paths or product names.
native-notice = 提示

# Context: application-owned interface text; do not translate paths or product names.
native-voice_unavailable = 語音無法使用

# Context: application-owned interface text; do not translate paths or product names.
native-type_on_device = 在裝置上輸入…

# Context: application-owned interface text; do not translate paths or product names.
native-checking_this_host = 正在檢查此主機…

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agents_to_control_devices = 允許代理程式控制裝置

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agent_control = 允許代理程式控制

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_device = 正在準備裝置…

# Context: application-owned interface text; do not translate paths or product names.
native-pull_request_sections = 提取要求分類

# Context: application-owned interface text; do not translate paths or product names.
native-open_review_comment_on_github = 在 GitHub 上開啟檢閱留言

# Context: application-owned interface text; do not translate paths or product names.
native-or_enter_a_website_address = 或輸入網站網址

# Context: application-owned interface text; do not translate paths or product names.
native-enter_a_website_address = 輸入網站網址

# Context: application-owned interface text; do not translate paths or product names.
native-go_to_address = 前往網址

# Context: application-owned interface text; do not translate paths or product names.
native-opens_in_your_default_browser = 在預設瀏覽器中開啟

# Context: application-owned interface text; do not translate paths or product names.
native-unarchive_thread = 還原討論串

# Context: application-owned interface text; do not translate paths or product names.
native-loading_permissions = 正在載入權限…

# Context: application-owned interface text; do not translate paths or product names.
native-deny_this_action = 拒絕此動作

# Context: application-owned interface text; do not translate paths or product names.
native-allow_for_this_chat = 允許此聊天

# Context: application-owned interface text; do not translate paths or product names.
native-always_allow_in_this_project = 在此專案中一律允許

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules = 已儲存的權限規則…

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules_c6bd67ad = 已儲存的權限規則

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_chat_choices = 重新整理已儲存的聊天選項

# Context: application-owned interface text; do not translate paths or product names.
native-dictation = 聽寫

# Context: application-owned interface text; do not translate paths or product names.
native-microphone = 麥克風

# Context: application-owned interface text; do not translate paths or product names.
native-shortcut = 快速鍵

# Context: application-owned interface text; do not translate paths or product names.
native-voice = 語音

# Context: application-owned interface text; do not translate paths or product names.
native-fuzzy_workspace_file_results = 工作區檔案模糊搜尋結果

# Context: application-owned interface text; do not translate paths or product names.
native-showing_the_first_200_matches = 顯示前 200 個符合項目

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_file_tree = 工作區檔案樹狀目錄

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_files = 工作區檔案

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_now = 立即重新整理

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_workspace_files_now = 立即重新整理工作區檔案

# Context: application-owned interface text; do not translate paths or product names.
native-keep_open = 保持開啟

# Context: application-owned interface text; do not translate paths or product names.
native-keep_editing = 繼續編輯

# Context: application-owned interface text; do not translate paths or product names.
native-reload_from_disk = 從磁碟重新載入

# Context: application-owned interface text; do not translate paths or product names.
native-discard_reload = 捨棄並重新載入

# Context: application-owned interface text; do not translate paths or product names.
native-open_links_in_zuse = 在 { -brand-name } 中開啟連結

# Context: application-owned interface text; do not translate paths or product names.
native-conversation_width = 對話寬度

# Context: application-owned interface text; do not translate paths or product names.
native-background_zoom = 背景縮放

# Context: application-owned interface text; do not translate paths or product names.
native-apply = 套用

# Context: application-owned interface text; do not translate paths or product names.
native-close_background_adjustment = 關閉背景調整

# Context: application-owned interface text; do not translate paths or product names.
native-imported = 已匯入

# Context: application-owned interface text; do not translate paths or product names.
native-linked = 已連結

# Context: application-owned interface text; do not translate paths or product names.
native-accent_color = 強調色

# Context: application-owned interface text; do not translate paths or product names.
native-match_wallpaper_colors = 配合背景圖片色彩

# Context: application-owned interface text; do not translate paths or product names.
native-glass = 毛玻璃

# Context: application-owned interface text; do not translate paths or product names.
native-new_thread_background = 新討論串背景

# Context: application-owned interface text; do not translate paths or product names.
native-wallpaper_folder = 背景圖片資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-background_effect = 背景效果

# Context: application-owned interface text; do not translate paths or product names.
native-check_permissions_again = 重新檢查權限

# Context: application-owned interface text; do not translate paths or product names.
native-appshots = 應用程式截圖

# Context: application-owned interface text; do not translate paths or product names.
native-capture = 擷取

# Context: application-owned interface text; do not translate paths or product names.
native-rename_device = 重新命名裝置

# Context: application-owned interface text; do not translate paths or product names.
native-other_devices = 其他裝置

# Context: application-owned interface text; do not translate paths or product names.
native-autosave = 自動儲存

# Context: application-owned interface text; do not translate paths or product names.
native-autosave_delay = 自動儲存延遲

# Context: application-owned interface text; do not translate paths or product names.
native-show_hidden_and_ignored_files = 顯示隱藏及忽略的檔案

# Context: application-owned interface text; do not translate paths or product names.
native-session_sounds = 工作階段提示音

# Context: application-owned interface text; do not translate paths or product names.
native-task_completed = 任務已完成

# Context: application-owned interface text; do not translate paths or product names.
native-input_required = 需要輸入

# Context: application-owned interface text; do not translate paths or product names.
native-errors_and_disconnections = 錯誤及連線中斷

# Context: application-owned interface text; do not translate paths or product names.
native-desktop_notifications = 桌面通知

# Context: application-owned interface text; do not translate paths or product names.
native-agent_updates = 代理程式更新

# Context: application-owned interface text; do not translate paths or product names.
native-only_when_in_the_background = 僅在背景執行時

# Context: application-owned interface text; do not translate paths or product names.
native-relay = 轉送

# Context: application-owned interface text; do not translate paths or product names.
native-start_when_zuse_opens = 開啟 { -brand-name } 時啟動

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_when_zuse_opens = 開啟 { -brand-name } 時啟動轉送

# Context: application-owned interface text; do not translate paths or product names.
native-relay_url = 轉送 URL

# Context: application-owned interface text; do not translate paths or product names.
native-host_credential = 主機認證資料

# Context: application-owned interface text; do not translate paths or product names.
native-thread_naming = 討論串命名

# Context: Git panel: button beside a wand; a model writes the commit message, or the pull request's title and description.
native-git_write = 撰寫

# Context: Git panel: tooltip of the button that writes a commit message from the staged changes.
native-git_write_commit = 根據已暫存的變更撰寫提交訊息

# Context: Git panel: the same button when nothing is staged.
native-git_write_stage_first = 暫存變更後即可撰寫提交訊息

# Context: Git panel, Create pull request: tooltip of the button that writes both fields.
native-git_write_pull_request = 撰寫標題和描述

# Context: Git panel: written text took the place of what the person had typed. Followed by an Undo button.
native-git_write_replaced = 已取代你輸入的內容。

# Context: Git panel: the reply could not be used.
native-git_write_failed = 無法讀取文字。請再試一次。

# Context: Git panel: no text came in time.
native-git_write_timed_out = 撰寫時間過長。請再試一次。

# Context: Git panel, number of changed files. $count (number).
native-git_changes_plural =
    { $count ->
        [one] 1 項變更
       *[other] { $count } 項變更
    }

# Context: Git panel, how many of the changed files are staged. $count (string).
native-git_staged = 已暫存 { $count } 項

# Context: Git panel, button that commits the staged files. $count (number).
native-git_commit_files_plural =
    { $count ->
        [one] 提交 1 個檔案
       *[other] 提交 { $count } 個檔案
    }

# Context: Create pull request, the base branch field while it is empty.
native-git_default_branch = 預設分支

# Context: Create pull request, the button that opens it.
native-git_create = 建立

# Context: Create pull request, link that shows a field for another base repository.
native-git_other_repository = 其他存放庫…

# Context: Diff tab, title when a branch has no changes. $base (string): branch it is compared with.
native-diff_nothing_new = 與 { $base } 相比沒有新變更

# Context: Diff tab, title when the branch itself is the base and has no changes. $base (string).
native-diff_nothing_new_on = { $base } 上沒有新變更

# Context: Diff tab, line under the title when there are no changes.
native-diff_nothing_new_hint = 編輯和提交會顯示在這裡。

# Context: Diff tab, title when the working tree is clean.
native-diff_all_committed = 所有變更皆已提交

# Context: Diff tab, title when the latest turn changed no files.
native-diff_nothing_this_turn = 本輪沒有變更

# Context: Diff tab, button under an empty view.
native-diff_show_branch = 顯示分支變更

# Context: Settings, General: heading for the short text Zuse writes itself.
native-writing = 撰寫

# Context: Settings, General: the model that writes short text.
native-writing_model = 撰寫模型

# Context: Settings, General: under "Writing model".
native-writing_model_description = 為工作階段命名，並撰寫提交訊息和拉取請求。預設由每個工作階段自己的代理程式使用小型模型完成。

# Context: Settings, General: the person's own instructions for written commit messages and pull requests.
native-git_instructions = 提交和拉取請求指示

# Context: Settings, General: under "Commit and pull request instructions".
native-git_instructions_description = Zuse 在這台電腦上撰寫提交訊息或拉取請求時都會遵循。

# Context: Settings, General: example instructions in the empty field.
native-git_instructions_placeholder = 例如：使用 Conventional Commits，描述保持簡短。

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_naming_choice = 重新整理已儲存的命名選項

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_folder = 使用此資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-use_the_default_worktree_location = 使用預設工作樹位置

# Context: application-owned interface text; do not translate paths or product names.
native-choose_worktree_folder = 選擇工作樹資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-custom_worktree_location = 自訂工作樹位置

# Context: application-owned interface text; do not translate paths or product names.
native-retry_loading_accounts = 重試載入帳戶

# Context: application-owned interface text; do not translate paths or product names.
native-delete_cloud_chat = 刪除雲端聊天？

# Context: application-owned interface text; do not translate paths or product names.
native-copy_install_command = 複製安裝指令

# Context: application-owned interface text; do not translate paths or product names.
native-retry_updates = 重試更新

# Context: application-owned interface text; do not translate paths or product names.
native-hosted_plugins = 託管外掛程式

# Context: application-owned interface text; do not translate paths or product names.
native-send_messages_with = 傳送訊息方式

# Context: application-owned interface text; do not translate paths or product names.
native-compact_mode = 精簡模式

# Context: application-owned interface text; do not translate paths or product names.
native-compact_model_picker = 精簡模型選擇器

# Context: application-owned interface text; do not translate paths or product names.
native-stop_agent_with_escape = 按 Escape 停止代理程式

# Context: application-owned interface text; do not translate paths or product names.
native-stop_active_agent_with_escape = 按 Escape 停止使用中的代理程式

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer = 直接引導

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer_description = 按 Enter 立即傳送給執行中的代理程式。Alt+Enter 一律加入佇列。

# Context: application-owned interface text; do not translate paths or product names.
native-steer_message = 傳送訊息以引導

# Context: application-owned interface text; do not translate paths or product names.
native-press_esc_again_to_clear = 再按一次 Esc 清除

# Context: application-owned interface text; do not translate paths or product names.
native-draft_stashed = 草稿已暫存

# Context: application-owned interface text; do not translate paths or product names.
native-stashed_drafts = 暫存的草稿

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_stashed = 尚無暫存內容

# Context: application-owned interface text; do not translate paths or product names.
native-search_sent_messages = 搜尋已傳送的訊息…

# Context: application-owned interface text; do not translate paths or product names.
native-sent_messages = 已傳送的訊息

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_messages = 沒有相符的訊息

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_to_search = 尚無已傳送的訊息

# Context: application-owned interface text; do not translate paths or product names.
native-remove_attachments_before_stashing = 暫存此草稿前請先移除附件。

# Context: application-owned interface text; do not translate paths or product names.
native-emoji = 表情符號

# Context: application-owned interface text; do not translate paths or product names.
native-open_pull_requests_in = 開啟提取要求的位置

# Context: application-owned interface text; do not translate paths or product names.
native-move_chats_and_settings_from_electron = 從 Electron 移轉聊天及設定

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron = 從 Electron 匯入

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron_f24edf6b = 從 Electron 匯入…

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_sync = 工作區同步

# Context: application-owned interface text; do not translate paths or product names.
native-delete_action = 刪除動作

# Context: application-owned interface text; do not translate paths or product names.
native-drop_sessions_here = 將工作階段拖曳至此處

# Context: application-owned interface text; do not translate paths or product names.
native-switching = 正在切換…

# Context: application-owned interface text; do not translate paths or product names.
native-new_side_chat = 新增側邊聊天

# Context: application-owned interface text; do not translate paths or product names.
native-add_action = 新增動作

# Context: application-owned interface text; do not translate paths or product names.

# Context: application-owned interface text; do not translate paths or product names.
native-open_voice = 開啟語音

# Context: application-owned interface text; do not translate paths or product names.
native-end_voice = 結束語音

# Context: application-owned interface text; do not translate paths or product names.
native-create_private_github_repository = 建立私人 GitHub 存放庫

# Context: application-owned interface text; do not translate paths or product names.
native-clone_from_url = 從 URL 複製

# Context: application-owned interface text; do not translate paths or product names.
native-load_more_repositories = 載入更多存放庫

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspace_details = 雲端工作區詳細資訊

# Context: application-owned interface text; do not translate paths or product names.
native-pause_workspace = 暫停工作區

# Context: application-owned interface text; do not translate paths or product names.
native-copy_local_sync_folder = 複製本機同步資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-retry_sync = 重試同步

# Context: application-owned interface text; do not translate paths or product names.
native-view_options = 檢視選項

# Context: application-owned interface text; do not translate paths or product names.
native-create_section = 建立區段

# Context: application-owned interface text; do not translate paths or product names.
native-clear_project_filter = 清除專案篩選

# Context: application-owned interface text; do not translate paths or product names.
native-filter_by_project = 依專案篩選

# Context: application-owned interface text; do not translate paths or product names.
native-loading_locations = 正在載入位置…

# Context: application-owned interface text; do not translate paths or product names.
native-cleaning_up_local_files = 正在清理本機檔案…

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_project = 開啟專案

# Context: application-owned interface text; do not translate paths or product names.
native-open_folder = 開啟資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-open_terminal = 開啟終端機

# Context: application-owned interface text; do not translate paths or product names.
native-loading_files = 正在載入檔案…

# Context: application-owned interface text; do not translate paths or product names.
native-open_visual = 開啟視覺內容

# Context: application-owned interface text; do not translate paths or product names.
native-reopen_visual = 重新開啟視覺內容

# Context: application-owned interface text; do not translate paths or product names.
native-opening_visual = 正在開啟視覺內容…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_group = 互動群組

# Context: application-owned interface text; do not translate paths or product names.
native-visual_tabs = 視覺內容索引標籤

# Context: application-owned interface text; do not translate paths or product names.
native-unsupported_visual_element = 不支援的視覺元素

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_canvas = 正在準備畫布…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_canvas = 互動畫布

# Context: application-owned interface text; do not translate paths or product names.
native-end_call = 結束通話

# Context: application-owned interface text; do not translate paths or product names.
native-resize_sidebar = 調整側邊欄大小

# Context: application-owned interface text; do not translate paths or product names.
native-managed_by_this_computer = 由此電腦管理

# Context: application-owned interface text; do not translate paths or product names.
native-browse_folders = 瀏覽資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-use_default = 使用預設值

# Context: application-owned interface text; do not translate paths or product names.
native-loading_folders = 正在載入資料夾…

# Context: application-owned interface text; do not translate paths or product names.
native-no_subfolders = 沒有子資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-enlarge_image = 放大圖片

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_preview = 正在準備預覽…

# Context: application-owned interface text; do not translate paths or product names.
native-could_not_render_this_preview = 無法呈現此預覽。

# Context: application-owned interface text; do not translate paths or product names.
native-load_preview = 載入預覽

# Context: application-owned interface text; do not translate paths or product names.
native-image_preview = 圖片預覽

# Context: application-owned interface text; do not translate paths or product names.
native-review_interrupted_tools = 檢閱中斷的工具

# Context: application-owned interface text; do not translate paths or product names.
native-copy_full_input = 複製完整輸入

# Context: application-owned interface text; do not translate paths or product names.
native-authorize_retry_after_inspection = 檢查後核准重試

# Context: application-owned interface text; do not translate paths or product names.
native-save_inspected_outcome = 儲存已檢查的結果

# Context: application-owned interface text; do not translate paths or product names.
native-copy_page = 複製頁面

# Context: application-owned interface text; do not translate paths or product names.
native-loading_tool_details = 正在載入工具詳細資訊…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_read = 重試讀取

# Context: application-owned interface text; do not translate paths or product names.
native-continue_in_browser = 在瀏覽器中繼續

# Context: application-owned interface text; do not translate paths or product names.
native-built_in = 內建

# Context: application-owned interface text; do not translate paths or product names.
native-agent_actions = 代理程式動作

# Context: application-owned interface text; do not translate paths or product names.
native-open_in_workspace = 在工作區中開啟

# Context: application-owned interface text; do not translate paths or product names.
native-web_preview = 網頁預覽

# Context: application-owned interface text; do not translate paths or product names.
native-loading_page = 正在載入頁面…

# Context: application-owned interface text; do not translate paths or product names.
native-delete_permanently = 永久刪除

# Context: application-owned interface text; do not translate paths or product names.
native-saved_chats = 已儲存的聊天

# Context: application-owned interface text; do not translate paths or product names.
native-no_threads_in_this_project = 此專案中沒有討論串

# Context: application-owned interface text; do not translate paths or product names.
native-context_window_usage = 上下文視窗用量

# Context: application-owned interface text; do not translate paths or product names.
native-context = 上下文

# Context: application-owned interface text; do not translate paths or product names.
native-window_used = 已用視窗

# Context: application-owned interface text; do not translate paths or product names.
native-preparing = 正在準備…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_selection = 重試選取來源

# Context: application-owned interface text; do not translate paths or product names.
native-clear_selected_source = 清除已選取來源

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_list = 重試載入來源清單

# Context: application-owned interface text; do not translate paths or product names.
native-enable_plugin = 啟用外掛程式

# Context: application-owned interface text; do not translate paths or product names.
native-back_to_settings = 返回設定

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_preset = 完成提示音預設

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_presets = 完成提示音預設

# Context: application-owned interface text; do not translate paths or product names.
native-return_to_controller = 返回控制端

# Context: application-owned interface text; do not translate paths or product names.
native-forget_paired_access = 忘記配對存取

# Context: application-owned interface text; do not translate paths or product names.
native-waiting = 正在等候…

# Context: application-owned interface text; do not translate paths or product names.
native-copy_url = 複製 URL

# Context: application-owned interface text; do not translate paths or product names.
native-local_stdio = 本機（stdio）

# Context: application-owned interface text; do not translate paths or product names.
native-dismiss_archive_error = 關閉封存錯誤提示

# Context: application-owned interface text; do not translate paths or product names.
native-reduce_motion = 減少動態效果

# Context: application-owned interface text; do not translate paths or product names.
native-motion = 動態效果

# Context: application-owned interface text; do not translate paths or product names.
native-pause_animations_in_background = 在背景暫停動畫

# Context: application-owned interface text; do not translate paths or product names.
native-provider_usage = 提供者用量

# Context: application-owned interface text; do not translate paths or product names.
native-no_provider_accounts_yet = 尚無提供者帳戶

# Context: application-owned interface text; do not translate paths or product names.
native-project_actions = 專案動作

# Context: application-owned interface text; do not translate paths or product names.
native-icon = 圖示

# Context: application-owned interface text; do not translate paths or product names.
native-run_on_worktree_creation = 建立工作樹時執行

# Context: application-owned interface text; do not translate paths or product names.
native-runs_on_new_worktrees = 在新工作樹中執行

# Context: application-owned interface text; do not translate paths or product names.
native-available_in_project_files = 可在專案檔案中取得

# Context: application-owned interface text; do not translate paths or product names.
native-review_and_import = 檢閱並匯入

# Context: application-owned interface text; do not translate paths or product names.
native-loading_project_actions = 正在載入專案動作…

# Context: application-owned interface text; do not translate paths or product names.
native-account_actions = 帳戶動作

# Context: application-owned interface text; do not translate paths or product names.
native-restore_draft = 還原草稿

# Context: application-owned interface text; do not translate paths or product names.
native-provider_update_policy = 提供者更新原則

# Context: application-owned interface text; do not translate paths or product names.
native-open_on_github = 在 GitHub 上開啟

# Context: application-owned interface text; do not translate paths or product names.
native-no_checks_reported = 未回報檢查結果。

# Context: application-owned interface text; do not translate paths or product names.
native-no_pull_requests_in_this_view = 此檢視中沒有提取要求。

# Context: application-owned interface text; do not translate paths or product names.
native-check_host = 檢查主機

# Context: application-owned interface text; do not translate paths or product names.
native-checked = 已檢查

# Context: application-owned interface text; do not translate paths or product names.
native-install_agent = 安裝代理程式

# Context: application-owned interface text; do not translate paths or product names.
native-local_synced = 本機（已同步）

# Context: application-owned interface text; do not translate paths or product names.
native-title_model = 標題模型

# Context: application-owned interface text; do not translate paths or product names.
native-follow_thread_agent = 跟隨討論串代理程式

# Context: application-owned interface text; do not translate paths or product names.
native-latest_turn = 最新回合

# Context: application-owned interface text; do not translate paths or product names.
native-history = 歷程記錄

# Context: application-owned interface text; do not translate paths or product names.
native-checking_changes = 正在檢查變更…

# Context: application-owned interface text; do not translate paths or product names.
native-agent_provider_updates = 代理程式提供者更新

# Context: application-owned interface text; do not translate paths or product names.
native-review = 檢閱

# Context: application-owned interface text; do not translate paths or product names.
native-new_messages_join_the_queue = 新訊息將加入佇列

# Context: application-owned interface text; do not translate paths or product names.
native-attach_images_or_files = 附加圖片或檔案

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_connections = 外掛程式與連線

# Context: application-owned interface text; do not translate paths or product names.
native-sessions = 工作階段

# Context: application-owned interface text; do not translate paths or product names.
native-folder_on_connected_host = 已連線主機上的資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-use_folder = 使用資料夾

# Context: application-owned interface text; do not translate paths or product names.
native-delete_image = 刪除映像

# Context: application-owned interface text; do not translate paths or product names.
native-view_boxd_build_logs = 檢視 boxd 建置記錄

# Context: application-owned interface text; do not translate paths or product names.
native-no_image_builds_yet = 尚無映像建置。

# Context: application-owned interface text; do not translate paths or product names.
native-runtime = 執行階段

# Context: application-owned interface text; do not translate paths or product names.
native-your_account_plugins_are_available_when_you_sign_in_with_the_same_zuse_account = 使用相同的 { -brand-name } 帳戶登入後，即可使用帳戶外掛程式。

# Context: application-owned interface text; do not translate paths or product names.
native-electron_only_preferences_were_preserved_with_the_backup_they_have_not_been_appl_1276c192 = 僅適用於 Electron 的偏好設定已隨備份保留，尚未套用為 GPUI 設定。

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_are_backed_up_command_based_electron_plugins_are_not_ye_76dff728 = 本機外掛程式定義已備份。GPUI 尚不支援以指令執行的 Electron 外掛程式。

# Context: application-owned interface text; do not translate paths or product names.
native-you_can_retry_an_interrupted_import_without_duplicating_chats = 您可以重試中斷的匯入，不會產生重複聊天。

# Context: application-owned interface text; do not translate paths or product names.
native-looking_for_electron_data = 正在尋找 Electron 資料…

# Context: application-owned interface text; do not translate paths or product names.
native-no_electron_profile_was_detected_on_this_computer = 未在此電腦上偵測到 Electron 設定檔。

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_will_be_backed_up_command_based_electron_plugins_are_no_37441bc7 = 將備份本機外掛程式定義。GPUI 尚不支援以指令執行的 Electron 外掛程式。

# Context: application-owned interface text; do not translate paths or product names.
native-imported_settings_replace_matching_gpui_preferences_other_gpui_preferences_stay_3e190ea2 = 匯入的設定將取代對應的 GPUI 偏好設定，其他 GPUI 偏好設定保持原樣。

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_participants_you_can_type_any_username = 沒有符合的參與者。您可以輸入任何 @username。

# Context: application-owned interface text; do not translate paths or product names.
native-inspect_the_tool_and_its_effects_before_authorizing_a_retry_saving_a_review_does_e9dcec1f = 核准重試前，請檢查工具及其影響。儲存檢閱結果不會執行任何動作。

# Context: application-owned interface text; do not translate paths or product names.
native-no_uncertain_tool_outcomes_remain = 沒有結果不確定的工具動作。

# Context: application-owned interface text; do not translate paths or product names.
native-let_agents_inspect_and_interact_with_the_device_in_this_chat = 允許代理程式在此聊天中檢查裝置並與其互動。

# Context: application-owned interface text; do not translate paths or product names.
native-checking_simulator_tools_on_the_chat_s_host = 正在檢查聊天主機上的模擬器工具…

# Context: application-owned interface text; do not translate paths or product names.
native-your_app_right_beside_your_chat = 應用程式就在聊天旁邊

# Context: application-owned interface text; do not translate paths or product names.
native-run_an_ios_simulator_or_android_emulator_on_this_chat_s_host = 在此聊天的主機上執行 iOS Simulator 或 Android 模擬器。

# Context: application-owned interface text; do not translate paths or product names.
native-no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh = 找不到裝置。請在 Xcode 中建立模擬器，或在 Android Studio 中建立 AVD，然後重新整理。

# Context: application-owned interface text; do not translate paths or product names.
native-inline_review_threads_are_unavailable_refresh_or_open_this_pull_request_on_githu_857cf31e = 行內檢閱討論無法使用。請重新整理，或在 GitHub 上開啟此提取要求以查看。

# Context: application-owned interface text; do not translate paths or product names.
native-localhost_opens_on_this_device_open_a_detected_preview_from_a_new_tab_to_reach_y_6c40a9dc = Localhost 會在此裝置上開啟。請在新索引標籤中開啟偵測到的預覽，以存取另一台裝置。

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_permissions_yet_choose_always_allow_on_an_approval_prompt_to_save_one = 尚無已儲存的權限。在核准提示中選擇「一律允許」即可儲存。

# Context: application-owned interface text; do not translate paths or product names.
native-only_allow_once_is_available_for_this_request = 此要求僅支援「允許一次」。

# Context: application-owned interface text; do not translate paths or product names.
native-large_file_preview_is_truncated_and_read_only = 大型檔案預覽已截斷且為唯讀。

# Context: application-owned interface text; do not translate paths or product names.
native-zuse_finds_light_and_dark_variants_automatically = { -brand-name } 會自動尋找淺色及深色版本。

# Context: application-owned interface text; do not translate paths or product names.
native-themes_colors_fonts_and_motion_for_this_app = 此應用程式的佈景主題、色彩、字型及動態效果。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_your_system_or_pin_a_light_or_dark_scheme = 跟隨系統，或固定使用淺色或深色配置。

# Context: application-owned interface text; do not translate paths or product names.
native-capture_an_app_window_and_attach_it_to_a_chat = 擷取應用程式視窗並附加至聊天。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_new_chats_start = 選擇新聊天的啟動方式。

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_computer_from_your_phone_a_browser_or_another_computer = 透過手機、瀏覽器或其他電腦使用此電腦。

# Context: application-owned interface text; do not translate paths or product names.
native-how_the_file_editor_saves_wraps_and_lists_files = 檔案編輯器的儲存、換行及檔案清單方式。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_when_zuse_alerts_you_about_agent_activity = 選擇 { -brand-name } 何時通知您代理程式活動。

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_once_to_save_its_configuration = 啟動一次轉送以儲存設定。

# Context: application-owned interface text; do not translate paths or product names.
native-leave_both_fields_blank_to_resume_the_saved_relay = 將兩個欄位留空以繼續已儲存的轉送。

# Context: application-owned interface text; do not translate paths or product names.
native-private_token_file_on_this_computer = 此電腦上的私人權杖檔案。

# Context: application-owned interface text; do not translate paths or product names.
native-name_threads_with_the_session_agent = 使用工作階段代理程式命名討論串

# Context: application-owned interface text; do not translate paths or product names.
native-retry_thread_naming_settings = 重試載入討論串命名設定

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_defaults_and_your_personal_app_preferences = 工作區預設設定及個人應用程式偏好。

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_a_newer_version_of_zuse = 檢查 { -brand-name } 是否有新版本。

# Context: application-owned interface text; do not translate paths or product names.
native-updates_itself_from_package_manager = 透過 { $manager } 安裝。{ -brand-name } 會自行更新，也可以使用 brew upgrade。

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager = 透過 { $manager } 安裝。更新指令：{ $command }

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager_steps = 您透過 { $manager } 安裝了 { -brand-name }。請在終端機中執行 { $command } 進行更新。新版本可能需要幾天才會在那裡提供。

# Context: application-owned interface text; do not translate paths or product names.
native-copy_update_command = 複製指令

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on = 檢查各提供者的安裝、登入及訂閱狀態。

# Context: application-owned interface text; do not translate paths or product names.
native-only_workspace_administrators_can_manage_these_connections = 只有工作區管理員可以管理這些連線。

# Context: application-owned interface text; do not translate paths or product names.
native-connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat = 連接目錄中的工具，讓代理程式可在任何聊天中使用。

# Context: application-owned interface text; do not translate paths or product names.
native-applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace = 在聊天首次使用外掛程式時套用。現有外掛程式工作階段保留其工作區。

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat = 外掛程式讓代理程式可在任何聊天中存取您常用的工具。

# Context: application-owned interface text; do not translate paths or product names.
native-this_workspace_is_on_another_computer = 此工作區位於另一台電腦上

# Context: application-owned interface text; do not translate paths or product names.
native-group_sessions_however_you_like = 依您的喜好將工作階段分組

# Context: application-owned interface text; do not translate paths or product names.
native-choose_a_known_repository_or_enter_a_path_on_the_engine_host = 選擇已知存放庫，或輸入引擎主機上的路徑。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_file_preview_editing_is_disabled = 部分檔案預覽 · 已停用編輯

# Context: application-owned interface text; do not translate paths or product names.
native-choose_where_new_worktrees_are_created_on_this_computer_existing_threads_keep_th_3906f74d = 選擇在此電腦上建立新工作樹的位置。現有討論串保留其目前的資料夾。

# Context: application-owned interface text; do not translate paths or product names.
native-local_storage_for_new_agent_worktrees = 新代理程式工作樹的本機儲存位置。

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_read_or_change_this_computer_s_worktree_location = 重新連線以讀取或變更此電腦的工作樹位置。

# Context: application-owned interface text; do not translate paths or product names.
native-this_folder_has_more_entries_enter_a_specific_path_to_open_it = 此資料夾還有更多項目。請輸入特定路徑以開啟。

# Context: application-owned interface text; do not translate paths or product names.
native-remove_this_thread_from_the_workspace_this_cannot_be_undone_here_project_files_are_kept = 要從工作區移除此討論串嗎？此動作無法在此復原，專案檔案會保留。

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_manage_this_thread = 重新連線以管理此討論串。

# Context: application-owned interface text; do not translate paths or product names.
native-this_thread_is_no_longer_in_the_workspace = 此討論串已不在工作區中。

# Context: application-owned interface text; do not translate paths or product names.
native-saved_variables_will_be_cleared = 將清除已儲存的變數。

# Context: application-owned interface text; do not translate paths or product names.
native-detailed_output_is_unavailable_for_this_result = 此結果沒有詳細輸出。

# Context: application-owned interface text; do not translate paths or product names.
native-embedded_pages_are_unavailable_in_this_browser_open_the_url_in_a_new_tab = 此瀏覽器不支援嵌入頁面。請在新索引標籤中開啟 URL。

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_running_project_preview_above_or_enter_a_website_address = 開啟上方執行中的專案預覽，或輸入網站網址。

# Context: application-owned interface text; do not translate paths or product names.
native-project_proxy_urls_are_local_to_the_execution_computer_use_a_published_url_from_f4d971d6 = 專案 Proxy URL 僅在執行電腦上可用。請在此瀏覽器中使用已發佈的 URL。

# Context: application-owned interface text; do not translate paths or product names.
native-this_permanently_removes_all_conversations_cloud_files_and_recovery_backups_for_cb2de551 = 這將永久刪除此聊天的所有對話、雲端檔案及復原備份，無法復原。

# Context: application-owned interface text; do not translate paths or product names.
native-push_this_branch_first_blank_base_and_repository_use_hosted_defaults = 請先推送此分支。基底分支及存放庫留空時使用託管預設值。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_status_actions_are_unavailable = 狀態不完整，無法執行動作。

# Context: application-owned interface text; do not translate paths or product names.
native-save_local_edits_before_returning_to_your_controller = 返回控制端前，請儲存本機編輯。

# Context: application-owned interface text; do not translate paths or product names.
native-this_reloads_the_tab_save_local_drafts_first = 這將重新載入索引標籤。請先儲存本機草稿。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_the_app_animates = 選擇應用程式的動畫方式。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_system_motion_preferences_keep_animations_still_or_allow_motion = 跟隨系統動態效果偏好、保持動畫靜止，或允許動畫。

# Context: application-owned interface text; do not translate paths or product names.
native-keep_animations_still_while_the_app_is_out_of_focus = 應用程式未取得焦點時保持動畫靜止。

# Context: application-owned interface text; do not translate paths or product names.
native-usage_and_plan_information_reported_by_your_signed_in_agents = 已登入代理程式回報的用量及方案資訊。

# Context: application-owned interface text; do not translate paths or product names.
native-sign_in_to_an_agent_to_see_its_plan_and_usage_here = 登入代理程式後，即可在此查看其方案及用量。

# Context: application-owned interface text; do not translate paths or product names.
native-save_commands_for_this_project_and_run_them_in_the_selected_thread_s_checkout = 為此專案儲存指令，並在所選討論串簽出的工作目錄中執行。

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_thread_in_a_project_to_manage_its_actions = 開啟專案中的討論串以管理其動作。

# Context: application-owned interface text; do not translate paths or product names.
native-commands_run_only_when_you_choose_run_or_when_enabled_for_new_worktrees = 指令僅在您選擇「執行」時執行，或在已啟用時為新工作樹執行。

# Context: application-owned interface text; do not translate paths or product names.
native-run_this_setup_command_when_a_new_worktree_is_created = 建立新工作樹時執行此設定指令。

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_actions_yet_add_a_command_or_import_one_below = 尚無已儲存的動作。請在下方新增或匯入指令。

# Context: application-owned interface text; do not translate paths or product names.
native-read_only_preview_restore_this_chat_to_continue_working = 唯讀預覽。還原此聊天以繼續工作。

# Context: application-owned interface text; do not translate paths or product names.
native-usage_not_reported_for_this_account = 未回報此帳戶的用量。

# Context: application-owned interface text; do not translate paths or product names.
native-recovered_drafts_review_chat_and_queue_before_restoring = 已找回的草稿 · 還原前請檢查聊天及佇列

# Context: application-owned interface text; do not translate paths or product names.
native-choose_which_agent_and_model_automatically_name_new_threads_on_this_computer = 選擇在此電腦上為新討論串自動命名的代理程式及模型。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_the_thread_s_agent_or_choose_a_specific_model_this_does_not_change_your_chat_model = 跟隨討論串代理程式，或選擇特定模型。這不會變更聊天模型。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_snapshot_refresh_to_check_for_more_changes = 快照不完整，請重新整理以檢查更多變更。

# Context: application-owned interface text; do not translate paths or product names.
native-this_removes_the_saved_cloud_image_and_stops_its_storage_charges_existing_worksp_8658360a = 這會刪除已儲存的雲端映像並停止收取其儲存費用。現有工作區、對話及檔案會保留。啟動新工作區前請建置另一個映像。

# Context: application-owned interface text; do not translate paths or product names.
native-undo = 復原

# Context: application-owned interface text; do not translate paths or product names.
native-redo = 重做

# Context: application-owned interface text; do not translate paths or product names.
native-cut = 剪下

# Context: application-owned interface text; do not translate paths or product names.
native-paste = 貼上

# Context: application-owned interface text; do not translate paths or product names.
native-select_all = 全選

# Context: application-owned interface text; do not translate paths or product names.
native-hide_zuse = 隱藏 { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-hide_others = 隱藏其他

# Context: application-owned interface text; do not translate paths or product names.
native-show_all = 全部顯示

# Context: application-owned interface text; do not translate paths or product names.
native-quit_zuse = 結束 { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-minimize = 縮小

# Context: application-owned interface text; do not translate paths or product names.
native-zoom = 縮放

# Context: application-owned interface text; do not translate paths or product names.
native-close_window = 關閉視窗

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_system = 外觀：跟隨系統

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_light = 外觀：淺色

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_dark = 外觀：深色

# Context: application-owned interface text; do not translate paths or product names.
native-services = 服務

# Context: application-owned interface text; do not translate paths or product names.
native-loading_diff = 正在載入差異

# Context: application-owned interface text; do not translate paths or product names.
native-merging = 正在合併

# Context: application-owned interface text; do not translate paths or product names.
native-requirements = 需求

# Context: application-owned interface text; do not translate paths or product names.
native-load_more = 載入更多…

# Context: application-owned interface text; do not translate paths or product names.
native-discard_changes = 捨棄變更

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_updates = 檢查更新

# Context: application-owned interface text; do not translate paths or product names.
native-usage_appears_after_the_first_response = 首次回覆後顯示用量。

# Context: application-owned interface text; do not translate paths or product names.
native-agent_access = 代理程式存取

# Context: application-owned interface text; do not translate paths or product names.
native-delete_saved_image = 刪除已儲存的映像？

# Context: application-owned interface text; do not translate paths or product names.
native-previous_builds = 先前的建置

# Context: application-owned interface text; do not translate paths or product names.
native-light = 淺色

# Context: application-owned interface text; do not translate paths or product names.
native-dark = 深色

# Context: application-owned interface text; do not translate paths or product names.
native-keyboard_shortcuts_for_the_browser_workspace = 瀏覽器工作區的鍵盤快速鍵。

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e = 檢查各提供者的安裝、登入及訂閱狀態。

# Context: application-owned interface text; do not translate paths or product names.
native-your_zuse_account_and_the_tools_shared_across_your_agents = 您的 { -brand-name } 帳戶及代理程式之間共用的工具。

# Context: application-owned interface text; do not translate paths or product names.
native-provider_accounts_plans_and_current_usage = 提供者帳戶、方案及目前用量。

# Context: application-owned interface text; do not translate paths or product names.
native-read_saved_conversations_or_restore_them_to_your_workspace = 閱讀已儲存的對話，或將其還原至工作區。

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces_beta = 雲端工作區（測試版）

# Context: application-owned interface text; do not translate paths or product names.
native-no_other_computers_yet = 還沒有其他電腦

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces = 雲端工作區

# Context: application-owned interface text; do not translate paths or product names.
native-accounts_usage = 帳戶與用量

# Context: application-owned interface text; do not translate paths or product names.
native-connect_github_and_your_coding_agents_then_keep_work_running_when_this_app_is_closed = 連接 GitHub 及程式設計代理程式，讓工作在應用程式關閉後繼續執行。

# Product name remains unchanged in every language.
-brand-name = Zuse

# Label, accessibility name and preview notice belong to the language control.
native-language_settings = { common-language }
    .aria-label = { common-language }
    .description = { common-draftNotice }

# Context: application-owned interface text.
native-partial_changes = 快照不完整，部分變更無法載入。

# Context: application-owned interface text.
native-copy_checkout = 複製簽出指令

# Context: application-owned interface text.
native-base_conflicts = GitHub 回報與基底分支存在衝突。

# Context: application-owned interface text.
native-forked_from = 分叉自

# Context: application-owned interface text.
native-up = 上一層

# Context: application-owned interface text.
native-drop_to_mention = 拖放以提及

# Context: application-owned interface text.
native-in_home = 個人目錄中

# Context: application-owned interface text.
native-current = 目前

# Context: application-owned interface text.
native-agent_options = 代理程式選項

# Context: new-chat landing screen and local account status.
native-what_build_today = 今天想打造什麼？

# Context: new-chat landing screen and local account status.
native-what_build_in = 想在 { $name } 中打造什麼？

# Context: new-chat landing screen and local account status.
native-start_conversation_shortcut = 按 Cmd/Ctrl N 開始對話

# Context: new-chat landing screen and local account status.
native-archived_threads = 已封存的討論串

# Context: new-chat landing screen and local account status.
native-no_matching_threads = 沒有符合的討論串

# Context: new-chat landing screen and local account status.
native-try_title_project_branch = 嘗試搜尋標題、專案或分支

# Context: new-chat landing screen and local account status.
native-composer_placeholder = 做任何事…

# Context: new-chat landing screen and local account status.
native-agent_default = 代理程式預設值

# Context: new-chat landing screen and local account status.
native-reconnecting = 正在重新連線至引擎…

# Context: new-chat landing screen and local account status.
native-loading_account = 正在載入帳戶…

# Context: new-chat landing screen and local account status.
native-account_unavailable = 帳戶不可用

# Context: new-chat landing screen and local account status.
native-reconnect_account = 重新連線至此電腦以載入已儲存的帳戶工作階段。

# Context: new-chat landing screen and local account status.
native-local_workspace = 本機工作區

# Context: new-chat landing screen and local account status.
native-no_messages_archived = 此封存聊天中沒有訊息。

# Labels for conversation and composer keyboard commands.
native-shortcut_previous_message = 上一則已傳送訊息
native-shortcut_next_message = 下一則已傳送訊息
native-shortcut_queue_message = 將訊息加入佇列
native-shortcut_delete_line_start = 刪除至行首
native-shortcut_delete_line_end = 刪除至行尾
native-shortcut_delete_word = 刪除前一個詞
native-shortcut_stop_agent = 停止代理程式（按兩次）
native-shortcut_show_shortcuts = 鍵盤快捷鍵
native-shortcut_sensitive_text = 顯示或隱藏敏感文字
native-shortcut_find_in_chat = 在聊天中尋找
native-shortcut_model_picker = 開啟模型選擇器
native-shortcut_reasoning = 切換推理強度
native-shortcut_fast_mode = 切換快速模式
native-shortcut_tool_details = 展開或收合工具詳細資料
native-shortcut_task_list = 切換工作清單
native-shortcut_stop_background = 停止背景工作
native-shortcut_yank = 貼上已刪除的文字
native-shortcut_yank_pop = 循環切換已刪除的文字
native-shortcut_stash = 暫存草稿
native-shortcut_history = 搜尋已傳送訊息

# Context: composer add menu and plan mode toggle.
native-composer_add_to_message = 新增到訊息

# Context: composer add menu and plan mode toggle.
native-composer_attach_images = 附加圖片

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_description = 檢查並提出方案，不修改檔案。

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_unavailable = 此代理程式無法使用

# Context: composer add menu and plan mode toggle.
native-composer_plan_chip = 計畫

# Context: composer add menu and plan mode toggle.
native-composer_cloud_plan_unavailable = 雲端啟動不支援計畫模式。請在開始前將其關閉。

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
native-whats_new_summary = 新增 { $added } · 改進 { $changed } · 修正 { $fixed }

# Context: "What's new" dialog primary button; closes it and hides the sidebar card for this version.
native-whats_new_got_it = 知道了

# Context: "What's new" dialog footer link to the website changelog with every release.
native-whats_new_all_releases = 所有版本

# Context: "What's new" dialog footer button; opens this release's full notes on the website changelog.
native-whats_new_full_release = 完整版本說明

# Context: "What's new" dialog footer, shows the next newer release.
native-whats_new_next = 下一個

# Context: "What's new" dialog footer, accessible label for the button showing the previous (older) release.
native-whats_new_previous = 上一個

# Context: "What's new" dialog, link to the rest of a release's notes. $count (number): changes not listed.
native-whats_new_more_plural =
    { $count ->
        [one] 還有 1 項變更
       *[other] 還有 { $count } 項變更
    }

# Context: tooltip on the close button of the sidebar "What's new" card.
native-whats_new_dismiss = 關閉

# Context: accessible label of the sidebar "What's new" card. $version (string): release version.
native-whats_new_open = 查看 Zuse { $version } 的新功能

# Context: app menu item under "Check for Updates", opens the release notes dialog for this version.
native-whats_new_menu = 新功能





# Context: composer tray, Background work row: running subagents. $count (number).
native-background_work_agents_plural =
    { $count ->
        [one] 1 個代理程式
       *[other] { $count } 個代理程式
    }

# Context: composer tray, Background work row: running background processes. $count (number).
native-background_work_tasks_plural =
    { $count ->
        [one] 1 個任務
       *[other] { $count } 個任務
    }

# Context: composer tray, accessible label of the Background work row while collapsed.
native-background_work_expand = 顯示背景工作

# Context: composer tray, accessible label of the Background work row while expanded.
native-background_work_collapse = 隱藏背景工作

# Context: composer tray, accessible label of a running subagent row; opens its transcript.
native-background_work_open_agent = 開啟代理程式

# Context: composer, caption under an attached context card's title (for example a pull request under review).
native-context_for_message = 此訊息的上下文

# Context: Settings, Storage: line under the page title.
native-storage_description = 查看 Zuse 在這台電腦上保存的內容，並移除不需要的部分。

# Context: Settings, Storage: heading over what Zuse keeps on disk. $size (string): total, e.g. 9.2 GB.
native-storage_used = Zuse 已使用 { $size }

# Context: Settings, Storage: under the heading. $size (string): free space on the disk.
native-storage_free = 此磁碟可用 { $size }

# Context: Settings, Storage: under the Worktrees row.
native-storage_worktrees_detail = 未封存聊天的資料夾

# Context: Settings, Storage: row for files saved from archived chats.
native-storage_archives = 已封存檔案

# Context: Settings, Storage: under that row.
native-storage_archives_detail = 從已封存聊天中保存、不在 Git 中的檔案

# Context: Settings, Storage: row for the saved starting point of each chat's latest turn.
native-storage_turns = 最近變更

# Context: Settings, Storage: under that row.
native-storage_turns_detail = 每個聊天最近一輪開始時的狀態，用於檢視變更

# Context: Settings, Storage: row for the conversations themselves.
native-storage_chats = 聊天

# Context: Settings, Storage: under that row.
native-storage_chats_detail = 訊息和聊天記錄

# Context: Settings, Storage: heading of the automatic cleanup card.
native-storage_cleanup = 自動清理

# Context: Settings, Storage: label of the age menu.
native-storage_limit = 移除已封存聊天中的大型檔案

# Context: Settings, Storage: under the age menu's label.
native-storage_limit_detail = 聊天、程式碼和小型檔案會保留。存放庫副本和資料庫只能由你移除。

# Context: Settings, Storage: age menu, off.
native-storage_never = 永不

# Context: Settings, Storage: age menu. $count (number): days after the chat was archived.
native-storage_days_plural =
    { $count ->
       *[other] { $count } 天後
    }

# Context: Settings, Storage: heading over the list of archives with large files.
native-storage_large = 已封存聊天中的大型檔案

# Context: Settings, Storage: under that heading.
native-storage_large_detail = 除非你將其移除，否則還原聊天時會一併還原。

# Context: Settings, Storage: shown instead of the list.
native-storage_empty = 已封存聊天中沒有大型檔案。

# Context: Settings, Storage: title of an archive whose chat is not known.
native-storage_unknown = 未知的聊天

# Context: Settings, Storage: button removing every listed large file.
native-storage_remove_all = 全部移除

# Context: Settings, Storage: button removing one file, or an archive's files.
native-storage_remove = 移除

# Context: Settings, Storage: button showing more archives.
native-storage_show_more = 顯示更多

# Context: Settings, Storage: dialog title. $size (string): what will be freed.
native-storage_confirm = 移除 { $size } 的檔案？

# Context: Settings, Storage: dialog text.
native-storage_confirm_body = 這些檔案無法復原。聊天、程式碼和小型檔案會保留。

# Context: Settings, Storage: dialog warning for repository copies and databases.
native-storage_confirm_work = 其中可能有未儲存在其他位置的工作。

# Context: Settings, Storage: dialog title when choosing an age limit.
native-storage_confirm_limit = 自動移除大型檔案？

# Context: Settings, Storage: dialog text. $size (string): what is removed right away.
native-storage_confirm_limit_now = 現在將移除 { $size }，之後封存達到此時間時會繼續移除。移除的檔案無法復原。聊天、程式碼和小型檔案會保留。

# Context: menu of Zuse's icon in the macOS menu bar or the Windows or Linux tray.
# Heading over the chats and Interns waiting for the user's answer or approval.
native-tray_needs_you = 等待您處理

# Context: tray menu, heading over the chats whose agent is running.
native-tray_working = 工作中

# Context: tray menu, heading over the chats used last.
native-tray_recent = 最近

# Context: tray menu, last row under a heading, opens Zuse. $count (number): chats left out.
native-tray_more_plural =
    { $count ->
        [one] 還有 1 個…
       *[other] 還有 { $count } 個…
    }

# Context: tray menu, a chat that has no title yet.
native-tray_untitled_chat = 未命名聊天

# Context: tray menu, captures the window in front and adds it to a chat.
native-tray_capture_appshot = 拍攝應用程式截圖…

# Context: tray menu while Appshots are turned off, opens their settings.
native-tray_set_up_appshots = 設定應用程式截圖…

# Context: tray menu, shows Zuse's window.
native-tray_open_zuse = 開啟 { -brand-name }

# Context: notification shown once, when the last window closes and Zuse stays in the tray.
native-tray_still_running = { -brand-name } 仍在執行

# Context: text of the same notification.
native-tray_still_running_body = 代理程式會繼續工作。可從系統匣圖示開啟或結束 { -brand-name }。

# Context: Settings, Storage: kind of file, an application.
native-storage_app = 應用程式

# Context: Settings, Storage: kind of file.
native-storage_installer = 安裝程式

# Context: Settings, Storage: kind of file.
native-storage_test_results = 測試結果

# Context: Settings, Storage: kind of file, a code library bundle.
native-storage_framework = 框架

# Context: Settings, Storage: kind of file, such as a zip.
native-storage_compressed = 壓縮檔

# Context: Settings, Storage: kind of folder, a Git repository.
native-storage_repository = 存放庫副本

# Context: Settings, Storage: kind of file.
native-storage_database = 資料庫

# Context: Settings, Storage: kind of file, anything else.
native-storage_file = 檔案

# Context: Settings, Storage: while sizes are read.
native-storage_measuring = 正在計算…

# Context: Settings, Storage: the selected computer runs an older version.
native-storage_outdated = 請更新這台電腦上的 Zuse 以檢視其儲存空間。

# Context: Settings, General: switch that covers sensitive text on screen.
native-hide_sensitive_text = 隱藏敏感文字

# Context: Settings, General: under that switch.
native-hide_sensitive_text_detail = 在分享或錄製螢幕時遮住金鑰、密碼、電子郵件和 IP 位址以及金額。複製和傳送仍使用真實文字。

# Context: tooltip of the button in the window's corner while that switch is on. It turns the switch off.
native-show_sensitive_text = 顯示敏感文字

# Context: in the middle of a window that is covered as a whole while that switch is on, above the button that turns the switch off.
native-window_covered = 隱藏敏感文字期間，此視窗會被遮住。

native-compact_idle_group = 長聊天

native-compact_idle = 壓縮較長的 Claude 聊天

native-compact_idle_detail = 隔一段時間後，Claude 需要重新讀取長聊天，速度慢，也會用掉更多方案額度。壓縮會以摘要取代聊天內容，這也會用掉一些方案額度。

native-compact_idle_on_return = 返回時

native-compact_idle_before_expiry = 快取過期前

native-compact_idle_never = 永不

native-compact_idle_on_return_detail = 當 Claude 不再快取該聊天時，訊息框中會出現「壓縮」按鈕。

native-compact_idle_before_expiry_detail = Zuse 會在快取即將過期時壓縮閒置的聊天。使用訂閱時約為最後一輪後一小時，使用 API 金鑰時為五分鐘。

native-compact_offer = 壓縮

native-compact_confirm = 壓縮此聊天？

native-compact_confirm_detail = Claude 已不再快取它，下一則訊息會重新讀取全部內容。壓縮後 Claude 只保留摘要，並會使用一些方案額度。你的訊息仍會留在這裡。

native-keep_awake_group = 睡眠

native-keep_awake = 讓這台電腦保持喚醒

native-keep_awake_detail = 聊天工作時防止電腦睡眠。螢幕仍可關閉。闔上螢幕或選擇睡眠時，電腦仍會睡眠。

native-keep_awake_plugged_in = 接上電源時

native-keep_awake_always = 一律

native-keep_awake_never = 永不

native-keep_awake_for_chat = 因「{ $chat }」保持喚醒

native-keep_awake_for_chats_plural =
    { $count ->
       *[other] 因 { $count } 個聊天保持喚醒
    }

native-keep_awake_elsewhere = 因另一個工作區中的聊天保持喚醒

native-keep_awake_on_battery = 有聊天正在工作，但這台電腦正在使用電池，可能會睡眠。

native-keep_awake_no_login_session = 此處無法使用。Linux 只在登入工作階段中提供此功能，而 Zuse 在沒有工作階段的情況下執行。

native-keep_awake_unsupported = 此處無法使用。這台電腦的系統不提供此功能。

native-keep_awake_this_computer = 正在讓這台電腦保持喚醒

native-keep_awake_computer = 正在讓 { $computer } 保持喚醒

native-keep_awake_computers_plural =
    { $count ->
       *[other] 正在讓 { $count } 台電腦保持喚醒
    }

native-keep_awake_when = 保持喚醒

native-keep_awake_when_detail = 聊天工作時不會睡眠。闔上螢幕仍會睡眠。

native-keep_awake_also_on_battery = 使用電池時也保持

native-keep_awake_also_on_battery_detail = 未接上電源時也不睡眠，更耗電。

native-keep_awake_can_sleep = 這台電腦現在可以睡眠

native-keep_awake_computer_can_sleep = { $computer } 現在可以睡眠

# Context: Approval card, a short button next to "Allow once": allow it for the whole chat.
native-permission_this_chat = 此聊天

# Context: Approval card, a short button next to "Allow once": allow it in the whole project from now on.
native-permission_always = 一律允許

# Context: Approval card, tooltip of the picker; quotes the two buttons.
native-permission_scope_tip = 「此聊天」和「一律允許」的範圍

# Context: Chat, an MCP server's view: button that agrees to what an MCP server's view asks.
native-mcp_app_allow = 允許

# Context: Chat, an MCP server's view: button that agrees, and to the same tool again while this view is open.
native-mcp_app_always = 在此一律允許

# Context: Chat, an MCP server's view: button that refuses what an MCP server's view asks.
native-mcp_app_deny = 不允許

# Context: Chat, an MCP server's view: question above the tool's arguments. $tool is the tool's name, $server the MCP server's.
native-mcp_app_run_tool = 允許此檢視在 { $server } 上執行「{ $tool }」嗎？

# Context: Chat, an MCP server's view: question above a web address.
native-mcp_app_open_link = 開啟此連結？

# Context: Chat, an MCP server's view: question above the message. $server is the MCP server's name.
native-mcp_app_send_message = 將來自 { $server } 的這則訊息傳送到聊天？

# Context: Chat, an MCP server's view: question above a file name.
native-mcp_app_save_file = 儲存此檔案？

# Context: Chat, an MCP server's view: button.
native-mcp_app_full_screen = 全螢幕

# Context: Chat, an MCP server's view: button.
native-mcp_app_exit_full_screen = 結束全螢幕

# Context: Chat, an MCP server's view: chip: the view can no longer reach its server.
native-mcp_app_ended = 未連線

# Context: Chat, an MCP server's view: tooltip of the chip.
native-mcp_app_ended_detail = 代理程式的工作階段已結束。這是最後的結果。

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_loading = 正在載入檢視…

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_waiting = 正在等待連線…

# Context: Chat, an MCP server's view: in place of the view, when the tool had no plain result.
native-mcp_app_failed = 無法顯示此檢視。

# Context: Chat, an MCP server's view: above the tool's plain result.
native-mcp_app_failed_result = 無法顯示此檢視。以下是工具的結果。

# Context: Chat, an MCP server's view: button that loads the view again.
native-mcp_app_retry = 重試
# Context: Shown on an agent's question when its answer could not leave: the chat's computer is not connected. The answer is kept.
native-question_not_connected = 未連線，你的回答未傳送。

# Context: Prompt links. Notice: an opened prompt link carries no text.
native-prompt_link_no_prompt = 該連結中沒有提示詞。

# Context: Prompt links. Notice: an opened prompt link's text is over the limit.
native-prompt_link_too_long = 該連結的提示詞超過 8,000 個字元。

# Context: Prompt links. Notice: every character of an opened prompt link was invisible.
native-prompt_link_only_hidden = 該連結的提示詞沒有可見文字。

# Context: Prompt links. Notice: an opened prompt link's repository isn't an address.
native-prompt_link_bad_repository = 無法讀取該連結中的儲存庫。

# Context: Prompt links. Notice: the new chat for a prompt link couldn't open.
native-prompt_link_no_chat = 無法為該連結開啟新聊天。

# Context: Prompt links. Button on a message you sent: copies a link that opens Zuse with this message written.
native-prompt_link_copy = 複製提示詞連結

# Context: Prompt links. Notice after copying a prompt link.
native-prompt_link_copied = 已複製提示詞連結

# Context: Prompt links. Notice after copying a prompt link of a message that also has attachments.
native-prompt_link_copied_text = 已複製連結，不含附件和備註

# Context: Prompt links. Notice: the text can't be a prompt link.
native-prompt_link_copy_too_long = 超過 8,000 個字元，無法放入連結。

# Context: Prompt links. Notice: nothing visible to put in a prompt link.
native-prompt_link_copy_empty = 沒有可放入連結的文字。

# Context: Prompt links. Dialog title: a prompt from a link, shown before it becomes a draft.
native-prompt_link_review_title = 請先查看此提示詞

# Context: Prompt links. Dialog text under "Check this prompt first".
native-prompt_link_review_body = 它來自一個連結。在你傳送之前，不會傳送任何內容。

# Context: Prompt links. Dialog title: a prompt link opened while the new chat already has a draft.
native-prompt_link_draft_title = 你有一份未傳送的草稿

# Context: Prompt links. Dialog text under "You have an unsent draft".
native-prompt_link_draft_body = 將此連結的提示詞加在下方，或取代其文字。

# Context: Prompt links. Dialog warning. $count (number): characters removed from the prompt.
native-prompt_link_hidden_plural =
    { $count ->
        [one] 已移除 1 個不可見字元。
       *[other] 已移除 { $count } 個不可見字元。
    }

# Context: Prompt links. Dialog warning: the prompt has long web addresses.
native-prompt_link_addresses = 訊息框會縮短網址。這裡顯示完整網址。

# Context: Prompt links. Dialog button: put the prompt below the draft.
native-prompt_link_add = 加入草稿

# Context: Prompt links. Dialog button: put the prompt in place of the draft's text.
native-prompt_link_replace = 取代文字

# Context: Prompt links. Dialog button: write the prompt into a new chat.
native-prompt_link_use = 使用提示詞

# Context: Prompt links. Notice. $name (text): the agent or model a prompt link asked for.
native-prompt_link_unavailable = { $name } 無法使用，使用預設設定

# Context: Settings, Voice: page subtitle.
native-dictation_about = 用說話代替打字。

# Context: Settings, Voice: label of the choice of who turns speech into text.
native-dictation_listener = 轉寫方式

# Context: A choice under "Transcribe with": the speech recognition built into macOS.
native-dictation_system = Apple 語音辨識

# Context: Under "Apple speech recognition".
native-dictation_system_note = 音訊只留在這部 Mac 上。

# Context: A choice under "Transcribe with": Zuse’s own speech model.
native-dictation_local = 這台電腦

# Context: Under "This computer".
native-dictation_local_note = 速度快，支援 14 種語言。音訊只留在這台電腦上。

# Context: A choice under "Transcribe with": a slower speech model that knows about 100 languages.
native-dictation_multilingual = 這台電腦，更多語言

# Context: Under "This computer, more languages".
native-dictation_multilingual_note = 速度較慢，支援約 100 種語言。音訊只留在這台電腦上。

# Context: Under the choice "Codex".
native-dictation_codex_note = 使用你的 Codex 登入將音訊傳送給 OpenAI。

# Context: Settings, Voice: Codex was chosen but nobody is signed in to it on this computer.
native-dictation_codex_missing = 請在「代理程式」中登入 Codex 後使用。

# Context: Settings, Voice: row about the downloaded speech model.
native-dictation_model = 語音模型

# Context: Settings, Voice: how large the downloaded speech model is.
native-dictation_model_size = 佔用這台電腦 { $size }

# Context: Settings, Voice: the speech model has to be downloaded before dictating.
native-dictation_model_missing = 只需下載一次，之後可離線使用。

# Context: Card above the microphone before the first dictation.
native-dictation_setup_title = 在這台電腦上聽寫

# Context: Card above the microphone before the first dictation.
native-dictation_setup_body = 下載一次後即可離線使用。你說的話只留在這台電腦上。

# Context: Button that downloads the speech model.
native-dictation_download = 下載 { $size }

# Context: Button that lets macOS download its own speech model.
native-dictation_download_system = 下載

# Context: Button that opens the other ways to dictate in Settings.
native-dictation_other = 其他選項

# Context: While the speech model downloads.
native-dictation_downloading = 正在下載語音模型

# Context: While macOS downloads its own speech model and gives no size.
native-dictation_downloading_note = 可能需要幾分鐘。

# Context: How much of the speech model has arrived, such as "120 MB of 335 MB".
native-dictation_progress = { $received } / { $total }

# Context: The download arrived and its checksum is compared.
native-dictation_checking = 正在檢查下載內容…

# Context: Heading of the card above the microphone once the speech model is there.
native-dictation_ready_title = 可以開始聽寫

# Context: The speech model is ready and the card above the microphone is still open.
native-dictation_ready = 按一下麥克風，然後說話。

# Context: The card above the microphone when the person had turned dictation off.
native-dictation_off = 聽寫已關閉

# Context: Under "Dictation is off".
native-dictation_off_body = 開啟後可以用說話代替打字。

# Context: Button that turns dictation on again.
native-dictation_turn_on = 開啟

# Context: Heading of the card above the microphone when the speech model could not be downloaded.
native-dictation_failed_title = 下載未完成

# Context: The speech model download failed.
native-dictation_problem_connection = 請檢查網路連線後重試。

# Context: The speech model download failed.
native-dictation_problem_disk = 磁碟空間不足。

# Context: The speech model download failed its checksum.
native-dictation_problem_checksum = 檔案已損毀，請重新下載。

# Context: The speech model download failed.
native-dictation_problem_other = 無法儲存語音模型，請重試。

# Context: Heading of the card above the microphone on a computer that can't run the speech model.
native-dictation_none_title = 使用 Codex 聽寫

# Context: Nothing on this computer can turn speech into text.
native-dictation_none = 這台電腦無法執行語音模型。請改為在「代理程式」中登入 Codex。

# Context: Heading of the card above the microphone when this computer's Zuse is too old.
native-dictation_outdated_title = Zuse 需要更新

# Context: The app is newer than the Zuse running on this computer.
native-dictation_outdated = 更新這台電腦上的 Zuse，即可無需帳號聽寫。

# Context: Settings, Voice: how the microphone in the message box works.
native-dictation_how = 按一下訊息框中的麥克風，然後說話。再按一下即可加入文字，也可以按住說話。

# Context: Settings, Voice: below the name of the dictation shortcut.
native-dictation_shortcut = 按一下開始，再按一下停止，也可以按住說話。

# Context: Settings, Voice: title above the person's own list of words.
native-dictation_words = 你的詞語

# Context: Settings, Voice: what the list of words is for.
native-dictation_words_about = 聽寫時應寫對的名稱和術語。讀音相同的詞也會更正。

# Context: Settings, Voice: placeholder for a new word. Tokio is a programming library; keep it.
native-dictation_word_write = 加入詞語，例如 Tokio

# Context: Settings, Voice: placeholder for what dictation writes instead of the word.
native-dictation_word_heard = 聽成（選填）

# Context: Settings, Voice: label of the button that removes a word from the list.
native-dictation_word_remove = 移除 { $word }

# Context: Stands in for the computer’s name, in the middle of a sentence.
native-dictation_your_computer = 你的電腦

# Context: Web, Settings, Voice: where dictated audio goes.
native-dictation_web_note = 音訊只會傳送到{ $computer }。

# Context: Web, Settings, Voice: under the choice named after the computer.
native-dictation_web_local_note = 速度快，支援 14 種語言。音訊只會傳送到{ $computer }。

# Context: Web: a slower speech model on the named computer.
native-dictation_web_multilingual = { $computer }，更多語言

# Context: Web, Settings, Voice: under the slower model.
native-dictation_web_multilingual_note = 速度較慢，支援約 100 種語言。音訊只會傳送到{ $computer }。

# Context: Web, Settings, Voice: under the choice "Codex".
native-dictation_web_codex_note = { $computer }會使用其 Codex 登入將音訊傳送給 OpenAI。

# Context: Web: title of the card above the microphone before the first dictation.
native-dictation_web_setup_title = 用{ $computer }聽寫

# Context: Web: card above the microphone before the first dictation.
native-dictation_web_setup = 下載一次後即可離線使用。音訊只會傳送到{ $computer }。

# Context: Web: the speech model is ready and the card above the microphone is still open.
native-dictation_web_ready = 選擇麥克風後說話。

# Context: Web: the browser app is newer than the Zuse on the computer.
native-dictation_web_outdated = 更新{ $computer }上的 Zuse，即可在此聽寫。

# Context: Web: nothing on the computer can turn speech into text.
native-dictation_web_none = { $computer }無法執行語音模型。在那裡登入 Codex 後即可聽寫。

# Context: Web, Settings, Voice: how large the downloaded speech model is.
native-dictation_web_model_size = 佔用{ $computer } { $size }

# Context: Web, Settings, Voice: how the microphone works.
native-dictation_web_how = 選擇訊息框中的麥克風並說話。再次選擇即可將文字加入訊息中。

# Context: The microphone button at rest.
native-dictation_start = 聽寫

# Context: Web: the browser opens the microphone.
native-dictation_web_opening = 正在開啟麥克風…

# Context: The microphone button while listening.
native-dictation_stop = 停止並加入文字

# Context: Web: the microphone button while the computer transcribes.
native-dictation_web_cancel = 正在轉寫。選擇即可取消。

# Context: Web: the recording had no words.
native-dictation_web_no_speech = 沒有聽到語音。

# Context: Web: the person or browser refused the microphone.
native-dictation_web_denied = 請在瀏覽器中允許此網站使用麥克風，然後重試。

# Context: Web: the device has no microphone.
native-dictation_web_no_microphone = 找不到麥克風。

# Context: Web: the microphone could not be opened.
native-dictation_web_microphone_failed = 麥克風未能開啟，請重試。

# Context: Web: the page was opened over plain HTTP.
native-dictation_web_insecure = 瀏覽器僅在透過 HTTPS 或在該電腦本機上開啟時才會分享麥克風。

# Context: Web: the transcription failed without a reason.
native-dictation_web_failed = 聽寫未成功。你的訊息沒有變更。

# Context: Settings switch: underline misspelled words in the message composer.
native-spelling_check = 檢查拼字

# Context: Settings: what the spelling switch does on desktop.
native-spelling_check_detail = 為訊息中拼錯的英文單字加上底線。按右鍵可查看建議。程式碼、路徑和命令不受影響。

# Context: Settings switch: fix typos while typing.
native-spelling_auto_correct = 自動校正

# Context: Settings: what the auto-correct switch does on desktop.
native-spelling_auto_correct_detail = 輸入完一個單字後，修正常見的英文錯字。復原可還原您輸入的內容。

# Context: Settings: the person's own dictionary.
native-spelling_words = 您新增的單字

# Context: Settings: what being in the person's own dictionary means.
native-spelling_words_detail = 不會加上底線，也不會校正。

# Context: Right-click menu of a misspelled word: accept it from now on.
native-spelling_add_word = 加入字典

# Context: Right-click menu of a misspelled word nothing is close to.
native-spelling_no_suggestions = 沒有建議

# Context: Web settings: the browser itself checks the spelling.
native-spelling_check_web_detail = 讓瀏覽器為訊息中拼錯的單字加上底線。

# Context: Web settings: the browser or touch keyboard itself corrects.
native-spelling_auto_correct_web_detail = 讓瀏覽器或鍵盤修正訊息中的輸入錯誤。

# Context: Settings, before the dictionary is downloaded: what spelling does and that it needs a download, offered by the button beside it.
native-spelling_install_detail = 為訊息中拼錯的英文單字加上底線並修正輸入錯誤。需要下載字典。訊息只在這台電腦上檢查。

# Context: Settings: the spelling dictionary is being downloaded.
native-spelling_downloading = 正在下載字典…

# Context: Settings: saving the downloaded spelling dictionary failed.
native-spelling_download_failed = 無法儲存字典，請重試。

# Context: Settings: the downloaded dictionary, with a button to remove it.
native-spelling_dictionary = 英文字典

# Context: Settings: the space the dictionary takes, such as 1 MB, and where checking happens.
native-spelling_dictionary_detail = 佔用 { $size }。訊息只在這台電腦上檢查。
