# Rust app additions. Draft translations; native-speaker screen review is pending.

# Context: application-owned interface text; do not translate paths or product names.
native-about_zuse = { -brand-name } について

# Context: application-owned interface text; do not translate paths or product names.
native-app_updates = アプリの更新

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests = プルリクエスト

# Context: application-owned interface text; do not translate paths or product names.
native-all_pull_requests = すべてのプルリクエスト

# Context: application-owned interface text; do not translate paths or product names.
native-open_repository = リポジトリを開く

# Context: application-owned interface text; do not translate paths or product names.
native-this_device = このデバイス

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_pull_requests = プルリクエストを更新

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests_to_show = 表示するプルリクエスト

# Context: application-owned interface text; do not translate paths or product names.
native-loading_pull_requests = プルリクエストを読み込み中

# Context: application-owned interface text; do not translate paths or product names.
native-clear_search = 検索をクリア

# Context: application-owned interface text; do not translate paths or product names.
native-add_comment = コメントを追加

# Context: application-owned interface text; do not translate paths or product names.
native-posting_comment = コメントを投稿中

# Context: application-owned interface text; do not translate paths or product names.
native-choose_folder = フォルダーを選択…

# Context: application-owned interface text; do not translate paths or product names.
native-no_repository_selected = リポジトリが未選択です

# Context: application-owned interface text; do not translate paths or product names.
native-loading_history = 履歴を読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-finding_a_checkout = チェックアウトを検索中…

# Context: application-owned interface text; do not translate paths or product names.
native-add_project_on_this_device = このデバイスにプロジェクトを追加

# Context: application-owned interface text; do not translate paths or product names.
native-set_up_dictation = 音声入力を設定

# Context: application-owned interface text; do not translate paths or product names.
native-none = なし

# Context: application-owned interface text; do not translate paths or product names.
native-settings_sections = 設定項目

# Context: application-owned interface text; do not translate paths or product names.
native-drop_here_to_unpin = ここにドロップして固定解除

# Context: application-owned interface text; do not translate paths or product names.
native-later = 後で

# Context: application-owned interface text; do not translate paths or product names.
native-start_fresh = 新しく始める

# Context: application-owned interface text; do not translate paths or product names.
native-fork_chat = チャットを分岐

# Context: transcript, tooltip of the pencil under a message you sent: the chat goes back to before it, and its text returns to the message box.
native-edit_from_here = ここから編集

# Context: dialog title before going back to an earlier message.
native-rewind_title = ここから編集しますか？

# Context: same dialog.
native-rewind_body = チャットとエージェントは、このメッセージの直前に戻ります。新しく送信するまでは元に戻せます。

# Context: same dialog, when the agent is working.
native-rewind_stops_work = エージェントはまだ作業中です。作業は停止します。

# Context: same dialog, heading of a list of files. $count (number).
native-rewind_files_changed_plural =
    { $count ->
        [one] その後 1 件のファイルが変更されました
       *[other] その後 { $count } 件のファイルが変更されました
    }

# Context: same dialog, last line of that list. $count (number): files not named.
native-rewind_more_files_plural =
    { $count ->
        [one] ほか 1 件
       *[other] ほか { $count } 件
    }

# Context: same dialog, under the list of files.
native-rewind_files_note = ファイルを戻すと、あなた自身の編集も取り消されます。コミット、プッシュ、このフォルダーの外にあるものは残ります。

# Context: same dialog, button: go back and leave the files as they are now.
native-rewind_keep_files = ファイルをそのままにする

# Context: same dialog, button: go back and return the files to how they were before the message.
native-rewind_put_back = ファイルを戻す

# Context: same dialog, button when files stay as they are.
native-rewind_go_back = 戻る

# Context: same dialog, why files can't be put back.
native-rewind_files_no_worktree = ファイルは今のまま残ります。Zuse がファイルを戻せるのはワークツリーの中だけです。

# Context: same dialog, why files can't be put back.
native-rewind_files_shared = 別のチャットがこのワークツリーを使っているため、ファイルは今のまま残ります。

# Context: same dialog, why files can't be put back. A Git merge or rebase stopped at conflicts.
native-rewind_files_conflicts = マージまたはリベースが終わっていないため、ファイルは今のまま残ります。

# Context: same dialog, why files can't be put back.
native-rewind_files_no_copy = ファイルは今のまま残ります。このメッセージより前のコピーがありません。

# Context: composer tray, next to Undo. $count (number): sent messages removed from the chat.
native-rewind_went_back_plural =
    { $count ->
        [one] メッセージ 1 件分戻りました
       *[other] メッセージ { $count } 件分戻りました
    }

# Context: composer tray, after "Went back 1 message": the files were put back as well.
native-rewind_files_too = ファイルも戻しました

# Context: notice after going back or undoing it. $names (string): file paths.
native-rewind_files_left = そのまま残したファイル: { $names }

# Context: notice when an agent chat could not go back to an earlier message. $error (string): why.
native-rewind_failed = 戻れませんでした: { $error }

# Context: notice when going back could not be undone. $error (string): why.
native-rewind_undo_failed = 元に戻せませんでした: { $error }

# Context: application-owned interface text; do not translate paths or product names.
native-preview_generated_image = 生成画像をプレビュー

# Context: application-owned interface text; do not translate paths or product names.
native-loading_generated_image = 生成画像を読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-generated_image_unavailable = 生成画像を利用できません

# Context: application-owned interface text; do not translate paths or product names.
native-loading_saved_conversation = 保存した会話を読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-notice = お知らせ

# Context: application-owned interface text; do not translate paths or product names.
native-voice_unavailable = 音声を利用できません

# Context: application-owned interface text; do not translate paths or product names.
native-type_on_device = デバイスに入力…

# Context: application-owned interface text; do not translate paths or product names.
native-checking_this_host = このホストを確認中…

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agents_to_control_devices = エージェントによるデバイス操作を許可

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agent_control = エージェントの操作を許可

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_device = デバイスを準備中…

# Context: application-owned interface text; do not translate paths or product names.
native-pull_request_sections = プルリクエストの項目

# Context: application-owned interface text; do not translate paths or product names.
native-open_review_comment_on_github = GitHub でレビューコメントを開く

# Context: application-owned interface text; do not translate paths or product names.
native-or_enter_a_website_address = またはウェブサイトのアドレスを入力

# Context: application-owned interface text; do not translate paths or product names.
native-enter_a_website_address = ウェブサイトのアドレスを入力

# Context: application-owned interface text; do not translate paths or product names.
native-go_to_address = アドレスに移動

# Context: application-owned interface text; do not translate paths or product names.
native-opens_in_your_default_browser = 既定のブラウザーで開きます

# Context: application-owned interface text; do not translate paths or product names.
native-unarchive_thread = スレッドのアーカイブを解除

# Context: application-owned interface text; do not translate paths or product names.
native-loading_permissions = 権限を読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-deny_this_action = この操作を拒否

# Context: application-owned interface text; do not translate paths or product names.
native-allow_for_this_chat = このチャットで許可

# Context: application-owned interface text; do not translate paths or product names.
native-always_allow_in_this_project = このプロジェクトで常に許可

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules = 保存した権限ルール…

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules_c6bd67ad = 保存した権限ルール

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_chat_choices = 保存したチャット設定を更新

# Context: application-owned interface text; do not translate paths or product names.
native-dictation = 音声入力

# Context: application-owned interface text; do not translate paths or product names.
native-microphone = マイク

# Context: application-owned interface text; do not translate paths or product names.
native-shortcut = ショートカット

# Context: application-owned interface text; do not translate paths or product names.
native-voice = 音声

# Context: application-owned interface text; do not translate paths or product names.
native-fuzzy_workspace_file_results = ワークスペースのあいまい検索結果

# Context: application-owned interface text; do not translate paths or product names.
native-showing_the_first_200_matches = 最初の200件を表示

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_file_tree = ワークスペースのファイルツリー

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_files = ワークスペースのファイル

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_now = 今すぐ更新

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_workspace_files_now = ワークスペースのファイルを今すぐ更新

# Context: application-owned interface text; do not translate paths or product names.
native-keep_open = 開いたままにする

# Context: application-owned interface text; do not translate paths or product names.
native-keep_editing = 編集を続ける

# Context: application-owned interface text; do not translate paths or product names.
native-reload_from_disk = ディスクから再読み込み

# Context: application-owned interface text; do not translate paths or product names.
native-discard_reload = 破棄して再読み込み

# Context: application-owned interface text; do not translate paths or product names.
native-open_links_in_zuse = { -brand-name } でリンクを開く

# Context: application-owned interface text; do not translate paths or product names.
native-conversation_width = 会話の幅

# Context: application-owned interface text; do not translate paths or product names.
native-background_zoom = 背景の拡大率

# Context: application-owned interface text; do not translate paths or product names.
native-apply = 適用

# Context: application-owned interface text; do not translate paths or product names.
native-close_background_adjustment = 背景の調整を閉じる

# Context: application-owned interface text; do not translate paths or product names.
native-imported = インポート済み

# Context: application-owned interface text; do not translate paths or product names.
native-linked = リンク済み

# Context: application-owned interface text; do not translate paths or product names.
native-accent_color = アクセントカラー

# Context: application-owned interface text; do not translate paths or product names.
native-match_wallpaper_colors = 壁紙の色に合わせる

# Context: application-owned interface text; do not translate paths or product names.
native-glass = ガラス

# Context: application-owned interface text; do not translate paths or product names.
native-new_thread_background = 新しいスレッドの背景

# Context: application-owned interface text; do not translate paths or product names.
native-wallpaper_folder = 壁紙フォルダー

# Context: application-owned interface text; do not translate paths or product names.
native-background_effect = 背景効果

# Context: application-owned interface text; do not translate paths or product names.
native-check_permissions_again = 権限を再確認

# Context: application-owned interface text; do not translate paths or product names.
native-appshots = アプリのスクリーンショット

# Context: application-owned interface text; do not translate paths or product names.
native-capture = 撮影

# Context: application-owned interface text; do not translate paths or product names.
native-rename_device = デバイス名を変更

# Context: application-owned interface text; do not translate paths or product names.
native-other_devices = 他のデバイス

# Context: application-owned interface text; do not translate paths or product names.
native-autosave = 自動保存

# Context: application-owned interface text; do not translate paths or product names.
native-autosave_delay = 自動保存の遅延

# Context: application-owned interface text; do not translate paths or product names.
native-show_hidden_and_ignored_files = 隠しファイルと無視されたファイルを表示

# Context: application-owned interface text; do not translate paths or product names.
native-session_sounds = セッションの通知音

# Context: application-owned interface text; do not translate paths or product names.
native-task_completed = タスク完了

# Context: application-owned interface text; do not translate paths or product names.
native-input_required = 入力が必要

# Context: application-owned interface text; do not translate paths or product names.
native-errors_and_disconnections = エラーと切断

# Context: application-owned interface text; do not translate paths or product names.
native-desktop_notifications = デスクトップ通知

# Context: application-owned interface text; do not translate paths or product names.
native-agent_updates = エージェントの更新

# Context: application-owned interface text; do not translate paths or product names.
native-only_when_in_the_background = バックグラウンド時のみ

# Context: application-owned interface text; do not translate paths or product names.
native-relay = リレー

# Context: application-owned interface text; do not translate paths or product names.
native-start_when_zuse_opens = { -brand-name } 起動時に開始

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_when_zuse_opens = { -brand-name } 起動時にリレーを開始

# Context: application-owned interface text; do not translate paths or product names.
native-relay_url = リレー URL

# Context: application-owned interface text; do not translate paths or product names.
native-host_credential = ホストの認証情報

# Context: application-owned interface text; do not translate paths or product names.
native-thread_naming = スレッドの命名

# Context: Git panel: button beside a wand; a model writes the commit message, or the pull request's title and description.
native-git_write = 書く

# Context: Git panel: tooltip of the button that writes a commit message from the staged changes.
native-git_write_commit = ステージ済みの変更からメッセージを書く

# Context: Git panel: the same button when nothing is staged.
native-git_write_stage_first = メッセージを書くには変更をステージしてください

# Context: Git panel, Create pull request: tooltip of the button that writes both fields.
native-git_write_pull_request = タイトルと説明を書く

# Context: Git panel: written text took the place of what the person had typed. Followed by an Undo button.
native-git_write_replaced = 入力した内容を置き換えました。

# Context: Git panel: the reply could not be used.
native-git_write_failed = テキストを読み取れませんでした。もう一度お試しください。

# Context: Git panel: no text came in time.
native-git_write_timed_out = 時間がかかりすぎました。もう一度お試しください。

# Context: Git panel, number of changed files. $count (number).
native-git_changes_plural =
    { $count ->
        [one] 1 件の変更
       *[other] { $count } 件の変更
    }

# Context: Git panel, how many of the changed files are staged. $count (string).
native-git_staged = { $count } 件をステージ済み

# Context: Git panel, button that commits the staged files. $count (number).
native-git_commit_files_plural =
    { $count ->
        [one] 1 ファイルをコミット
       *[other] { $count } ファイルをコミット
    }

# Context: Create pull request, the base branch field while it is empty.
native-git_default_branch = 既定のブランチ

# Context: Create pull request, the button that opens it.
native-git_create = 作成

# Context: Create pull request, link that shows a field for another base repository.
native-git_other_repository = 別のリポジトリ…

# Context: Diff tab, title when a branch has no changes. $base (string): branch it is compared with.
native-diff_nothing_new = { $base } と比べて新しい変更はありません

# Context: Diff tab, title when the branch itself is the base and has no changes. $base (string).
native-diff_nothing_new_on = { $base } に新しい変更はありません

# Context: Diff tab, line under the title when there are no changes.
native-diff_nothing_new_hint = 編集とコミットがここに表示されます。

# Context: Diff tab, title when the working tree is clean.
native-diff_all_committed = すべてコミット済みです

# Context: Diff tab, title when the latest turn changed no files.
native-diff_nothing_this_turn = このターンでは変更がありません

# Context: Diff tab, button under an empty view.
native-diff_show_branch = ブランチの変更を表示

# Context: Settings, General: heading for the short text Zuse writes itself.
native-writing = 文章作成

# Context: Settings, General: the model that writes short text.
native-writing_model = 文章作成モデル

# Context: Settings, General: under "Writing model".
native-writing_model_description = スレッドに名前を付け、コミットメッセージとプルリクエストを書きます。既定では、各スレッドのエージェントが小さなモデルで行います。

# Context: Settings, General: the person's own instructions for written commit messages and pull requests.
native-git_instructions = コミットとプルリクエストの指示

# Context: Settings, General: under "Commit and pull request instructions".
native-git_instructions_description = このコンピュータで Zuse がコミットメッセージやプルリクエストを書くときに従います。

# Context: Settings, General: example instructions in the empty field.
native-git_instructions_placeholder = 例: Conventional Commits を使い、説明は短くする。

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_naming_choice = 保存した命名設定を更新

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_folder = このフォルダーを使用

# Context: application-owned interface text; do not translate paths or product names.
native-use_the_default_worktree_location = 既定のワークツリーの場所を使用

# Context: application-owned interface text; do not translate paths or product names.
native-choose_worktree_folder = ワークツリーフォルダーを選択

# Context: application-owned interface text; do not translate paths or product names.
native-custom_worktree_location = ワークツリーの保存先

# Context: application-owned interface text; do not translate paths or product names.
native-retry_loading_accounts = アカウントの読み込みを再試行

# Context: application-owned interface text; do not translate paths or product names.
native-delete_cloud_chat = クラウドチャットを削除しますか？

# Context: application-owned interface text; do not translate paths or product names.
native-copy_install_command = インストールコマンドをコピー

# Context: application-owned interface text; do not translate paths or product names.
native-retry_updates = 更新を再試行

# Context: application-owned interface text; do not translate paths or product names.
native-hosted_plugins = ホストされたプラグイン

# Context: application-owned interface text; do not translate paths or product names.
native-send_messages_with = メッセージの送信方法

# Context: application-owned interface text; do not translate paths or product names.
native-compact_mode = コンパクトモード

# Context: application-owned interface text; do not translate paths or product names.
native-compact_model_picker = コンパクトなモデル選択

# Context: application-owned interface text; do not translate paths or product names.
native-stop_agent_with_escape = Escape でエージェントを停止

# Context: application-owned interface text; do not translate paths or product names.
native-stop_active_agent_with_escape = Escape で実行中のエージェントを停止

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer = 直接ステア

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer_description = Enter で実行中のエージェントにすぐ送信します。Alt+Enter は常にキューに追加します。

# Context: application-owned interface text; do not translate paths or product names.
native-steer_message = メッセージでステア

# Context: application-owned interface text; do not translate paths or product names.
native-press_esc_again_to_clear = もう一度 Esc を押すとクリアします

# Context: application-owned interface text; do not translate paths or product names.
native-draft_stashed = 下書きを保管しました

# Context: application-owned interface text; do not translate paths or product names.
native-stashed_drafts = 保管した下書き

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_stashed = まだ保管した下書きはありません

# Context: application-owned interface text; do not translate paths or product names.
native-search_sent_messages = 送信済みメッセージを検索…

# Context: application-owned interface text; do not translate paths or product names.
native-sent_messages = 送信済みメッセージ

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_messages = 一致するメッセージはありません

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_to_search = まだ送信済みメッセージはありません

# Context: application-owned interface text; do not translate paths or product names.
native-remove_attachments_before_stashing = この下書きを保管する前に添付ファイルを削除してください。

# Context: application-owned interface text; do not translate paths or product names.
native-emoji = 絵文字

# Context: application-owned interface text; do not translate paths or product names.
native-open_pull_requests_in = プルリクエストを開く場所

# Context: application-owned interface text; do not translate paths or product names.
native-move_chats_and_settings_from_electron = Electron からチャットと設定を移行

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron = Electron からインポート

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron_f24edf6b = Electron からインポート…

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_sync = ワークスペースの同期

# Context: application-owned interface text; do not translate paths or product names.
native-delete_action = アクションを削除

# Context: application-owned interface text; do not translate paths or product names.
native-drop_sessions_here = セッションをここにドロップ

# Context: application-owned interface text; do not translate paths or product names.
native-switching = 切り替え中…

# Context: application-owned interface text; do not translate paths or product names.
native-new_side_chat = サイドチャットを作成

# Context: application-owned interface text; do not translate paths or product names.
native-add_action = アクションを追加

# Context: application-owned interface text; do not translate paths or product names.

# Context: application-owned interface text; do not translate paths or product names.
native-open_voice = 音声を開く

# Context: application-owned interface text; do not translate paths or product names.
native-end_voice = 音声を終了

# Context: application-owned interface text; do not translate paths or product names.
native-create_private_github_repository = プライベート GitHub リポジトリを作成

# Context: application-owned interface text; do not translate paths or product names.
native-clone_from_url = URL からクローン

# Context: application-owned interface text; do not translate paths or product names.
native-load_more_repositories = リポジトリをさらに読み込む

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspace_details = クラウドワークスペースの詳細

# Context: application-owned interface text; do not translate paths or product names.
native-pause_workspace = ワークスペースを一時停止

# Context: application-owned interface text; do not translate paths or product names.
native-copy_local_sync_folder = ローカル同期フォルダーをコピー

# Context: application-owned interface text; do not translate paths or product names.
native-retry_sync = 同期を再試行

# Context: application-owned interface text; do not translate paths or product names.
native-view_options = 表示オプション

# Context: application-owned interface text; do not translate paths or product names.
native-create_section = セクションを作成

# Context: application-owned interface text; do not translate paths or product names.
native-clear_project_filter = プロジェクトフィルターを解除

# Context: application-owned interface text; do not translate paths or product names.
native-filter_by_project = プロジェクトで絞り込み

# Context: application-owned interface text; do not translate paths or product names.
native-loading_locations = 場所を読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-cleaning_up_local_files = ローカルファイルを整理中…

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_project = プロジェクトを開く

# Context: application-owned interface text; do not translate paths or product names.
native-open_folder = フォルダーを開く

# Context: application-owned interface text; do not translate paths or product names.
native-open_terminal = ターミナルを開く

# Context: application-owned interface text; do not translate paths or product names.
native-loading_files = ファイルを読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-open_visual = ビジュアルを開く

# Context: application-owned interface text; do not translate paths or product names.
native-reopen_visual = ビジュアルを再度開く

# Context: application-owned interface text; do not translate paths or product names.
native-opening_visual = ビジュアルを開いています…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_group = 対話型グループ

# Context: application-owned interface text; do not translate paths or product names.
native-visual_tabs = ビジュアルのタブ

# Context: application-owned interface text; do not translate paths or product names.
native-unsupported_visual_element = 未対応のビジュアル要素

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_canvas = キャンバスを準備中…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_canvas = 対話型キャンバス

# Context: application-owned interface text; do not translate paths or product names.
native-end_call = 通話を終了

# Context: application-owned interface text; do not translate paths or product names.
native-resize_sidebar = サイドバーのサイズを変更

# Context: application-owned interface text; do not translate paths or product names.
native-managed_by_this_computer = このコンピューターで管理

# Context: application-owned interface text; do not translate paths or product names.
native-browse_folders = フォルダーを参照

# Context: application-owned interface text; do not translate paths or product names.
native-use_default = 既定値を使用

# Context: application-owned interface text; do not translate paths or product names.
native-loading_folders = フォルダーを読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-no_subfolders = サブフォルダーはありません

# Context: application-owned interface text; do not translate paths or product names.
native-enlarge_image = 画像を拡大

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_preview = プレビューを準備中…

# Context: application-owned interface text; do not translate paths or product names.
native-could_not_render_this_preview = プレビューを表示できませんでした。

# Context: application-owned interface text; do not translate paths or product names.
native-load_preview = プレビューを読み込む

# Context: application-owned interface text; do not translate paths or product names.
native-image_preview = 画像プレビュー

# Context: application-owned interface text; do not translate paths or product names.
native-review_interrupted_tools = 中断したツールを確認

# Context: application-owned interface text; do not translate paths or product names.
native-copy_full_input = 入力全体をコピー

# Context: application-owned interface text; do not translate paths or product names.
native-authorize_retry_after_inspection = 確認後に再試行を許可

# Context: application-owned interface text; do not translate paths or product names.
native-save_inspected_outcome = 確認結果を保存

# Context: application-owned interface text; do not translate paths or product names.
native-copy_page = ページをコピー

# Context: application-owned interface text; do not translate paths or product names.
native-loading_tool_details = ツールの詳細を読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_read = 読み込みを再試行

# Context: application-owned interface text; do not translate paths or product names.
native-continue_in_browser = ブラウザーで続行

# Context: application-owned interface text; do not translate paths or product names.
native-built_in = 組み込み

# Context: application-owned interface text; do not translate paths or product names.
native-agent_actions = エージェントのアクション

# Context: application-owned interface text; do not translate paths or product names.
native-open_in_workspace = ワークスペースで開く

# Context: application-owned interface text; do not translate paths or product names.
native-web_preview = ウェブプレビュー

# Context: application-owned interface text; do not translate paths or product names.
native-loading_page = ページを読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-delete_permanently = 完全に削除

# Context: application-owned interface text; do not translate paths or product names.
native-saved_chats = 保存したチャット

# Context: application-owned interface text; do not translate paths or product names.
native-no_threads_in_this_project = このプロジェクトにスレッドはありません

# Context: application-owned interface text; do not translate paths or product names.
native-context_window_usage = コンテキストウィンドウの使用量

# Context: application-owned interface text; do not translate paths or product names.
native-context = コンテキスト

# Context: application-owned interface text; do not translate paths or product names.
native-window_used = ウィンドウ使用量

# Context: application-owned interface text; do not translate paths or product names.
native-preparing = 準備中…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_selection = ソース選択を再試行

# Context: application-owned interface text; do not translate paths or product names.
native-clear_selected_source = 選択したソースを解除

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_list = ソース一覧を再読み込み

# Context: application-owned interface text; do not translate paths or product names.
native-enable_plugin = プラグインを有効化

# Context: application-owned interface text; do not translate paths or product names.
native-back_to_settings = 設定に戻る

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_preset = 完了音のプリセット

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_presets = 完了音のプリセット

# Context: application-owned interface text; do not translate paths or product names.
native-return_to_controller = コントローラーに戻る

# Context: application-owned interface text; do not translate paths or product names.
native-forget_paired_access = ペアリングしたアクセスを削除

# Context: application-owned interface text; do not translate paths or product names.
native-waiting = 待機中…

# Context: application-owned interface text; do not translate paths or product names.
native-copy_url = URL をコピー

# Context: application-owned interface text; do not translate paths or product names.
native-local_stdio = ローカル（stdio）

# Context: application-owned interface text; do not translate paths or product names.
native-dismiss_archive_error = アーカイブエラーを閉じる

# Context: application-owned interface text; do not translate paths or product names.
native-reduce_motion = 視覚効果を減らす

# Context: application-owned interface text; do not translate paths or product names.
native-motion = 視覚効果

# Context: application-owned interface text; do not translate paths or product names.
native-pause_animations_in_background = バックグラウンドでアニメーションを一時停止

# Context: application-owned interface text; do not translate paths or product names.
native-provider_usage = プロバイダーの使用量

# Context: application-owned interface text; do not translate paths or product names.
native-no_provider_accounts_yet = プロバイダーのアカウントがありません

# Context: application-owned interface text; do not translate paths or product names.
native-project_actions = プロジェクトのアクション

# Context: application-owned interface text; do not translate paths or product names.
native-icon = アイコン

# Context: application-owned interface text; do not translate paths or product names.
native-run_on_worktree_creation = ワークツリー作成時に実行

# Context: application-owned interface text; do not translate paths or product names.
native-runs_on_new_worktrees = 新しいワークツリーで実行

# Context: application-owned interface text; do not translate paths or product names.
native-available_in_project_files = プロジェクトファイルで利用可能

# Context: application-owned interface text; do not translate paths or product names.
native-review_and_import = 確認してインポート

# Context: application-owned interface text; do not translate paths or product names.
native-loading_project_actions = プロジェクトのアクションを読み込み中…

# Context: application-owned interface text; do not translate paths or product names.
native-account_actions = アカウントのアクション

# Context: application-owned interface text; do not translate paths or product names.
native-restore_draft = 下書きを復元

# Context: application-owned interface text; do not translate paths or product names.
native-provider_update_policy = プロバイダーの更新ポリシー

# Context: application-owned interface text; do not translate paths or product names.
native-open_on_github = GitHub で開く

# Context: application-owned interface text; do not translate paths or product names.
native-no_checks_reported = チェック結果はありません。

# Context: application-owned interface text; do not translate paths or product names.
native-no_pull_requests_in_this_view = この表示にプルリクエストはありません。

# Context: application-owned interface text; do not translate paths or product names.
native-check_host = ホストを確認

# Context: application-owned interface text; do not translate paths or product names.
native-checked = 確認済み

# Context: application-owned interface text; do not translate paths or product names.
native-install_agent = エージェントをインストール

# Context: application-owned interface text; do not translate paths or product names.
native-local_synced = ローカル（同期済み）

# Context: application-owned interface text; do not translate paths or product names.
native-title_model = タイトル用モデル

# Context: application-owned interface text; do not translate paths or product names.
native-follow_thread_agent = スレッドのエージェントに従う

# Context: application-owned interface text; do not translate paths or product names.
native-latest_turn = 最新のターン

# Context: application-owned interface text; do not translate paths or product names.
native-history = 履歴

# Context: application-owned interface text; do not translate paths or product names.
native-checking_changes = 変更を確認中…

# Context: application-owned interface text; do not translate paths or product names.
native-agent_provider_updates = エージェントプロバイダーの更新

# Context: application-owned interface text; do not translate paths or product names.
native-review = レビュー

# Context: application-owned interface text; do not translate paths or product names.
native-new_messages_join_the_queue = 新しいメッセージはキューに追加されます

# Context: application-owned interface text; do not translate paths or product names.
native-attach_images_or_files = 画像やファイルを添付

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_connections = プラグインと接続

# Context: application-owned interface text; do not translate paths or product names.
native-sessions = セッション

# Context: application-owned interface text; do not translate paths or product names.
native-folder_on_connected_host = 接続先ホストのフォルダー

# Context: application-owned interface text; do not translate paths or product names.
native-use_folder = フォルダーを使用

# Context: application-owned interface text; do not translate paths or product names.
native-delete_image = イメージを削除

# Context: application-owned interface text; do not translate paths or product names.
native-view_boxd_build_logs = boxd ビルドログを表示

# Context: application-owned interface text; do not translate paths or product names.
native-no_image_builds_yet = イメージのビルドはまだありません。

# Context: application-owned interface text; do not translate paths or product names.
native-runtime = ランタイム

# Context: application-owned interface text; do not translate paths or product names.
native-your_account_plugins_are_available_when_you_sign_in_with_the_same_zuse_account = 同じ { -brand-name } アカウントでサインインすると、アカウントのプラグインを利用できます。

# Context: application-owned interface text; do not translate paths or product names.
native-electron_only_preferences_were_preserved_with_the_backup_they_have_not_been_appl_1276c192 = Electron 専用の設定はバックアップに保存されています。GPUI の設定には適用されていません。

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_are_backed_up_command_based_electron_plugins_are_not_ye_76dff728 = ローカルプラグインの定義はバックアップ済みです。コマンド型の Electron プラグインは GPUI では未対応です。

# Context: application-owned interface text; do not translate paths or product names.
native-you_can_retry_an_interrupted_import_without_duplicating_chats = 中断したインポートを再試行しても、チャットは重複しません。

# Context: application-owned interface text; do not translate paths or product names.
native-looking_for_electron_data = Electron のデータを検索中…

# Context: application-owned interface text; do not translate paths or product names.
native-no_electron_profile_was_detected_on_this_computer = このコンピューターに Electron プロファイルが見つかりません。

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_will_be_backed_up_command_based_electron_plugins_are_no_37441bc7 = ローカルプラグインの定義をバックアップします。コマンド型の Electron プラグインは GPUI では未対応です。

# Context: application-owned interface text; do not translate paths or product names.
native-imported_settings_replace_matching_gpui_preferences_other_gpui_preferences_stay_3e190ea2 = インポートした設定は対応する GPUI 設定を置き換えます。他の GPUI 設定は維持されます。

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_participants_you_can_type_any_username = 一致する参加者はいません。任意の @username を入力できます。

# Context: application-owned interface text; do not translate paths or product names.
native-inspect_the_tool_and_its_effects_before_authorizing_a_retry_saving_a_review_does_e9dcec1f = 再試行を許可する前にツールとその影響を確認してください。確認結果を保存しても何も実行されません。

# Context: application-owned interface text; do not translate paths or product names.
native-no_uncertain_tool_outcomes_remain = 結果が不明なツール操作は残っていません。

# Context: application-owned interface text; do not translate paths or product names.
native-let_agents_inspect_and_interact_with_the_device_in_this_chat = このチャットでエージェントがデバイスを確認・操作できるようにします。

# Context: application-owned interface text; do not translate paths or product names.
native-checking_simulator_tools_on_the_chat_s_host = チャットのホストでシミュレーターツールを確認中…

# Context: application-owned interface text; do not translate paths or product names.
native-your_app_right_beside_your_chat = チャットのすぐ隣にアプリを表示

# Context: application-owned interface text; do not translate paths or product names.
native-run_an_ios_simulator_or_android_emulator_on_this_chat_s_host = このチャットのホストで iOS Simulator または Android エミュレーターを実行します。

# Context: application-owned interface text; do not translate paths or product names.
native-no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh = デバイスが見つかりません。Xcode でシミュレーター、または Android Studio で AVD を作成して更新してください。

# Context: application-owned interface text; do not translate paths or product names.
native-inline_review_threads_are_unavailable_refresh_or_open_this_pull_request_on_githu_857cf31e = インラインレビューを利用できません。更新するか GitHub でこのプルリクエストを開いてください。

# Context: application-owned interface text; do not translate paths or product names.
native-localhost_opens_on_this_device_open_a_detected_preview_from_a_new_tab_to_reach_y_6c40a9dc = Localhost はこのデバイスで開きます。検出されたプレビューを新しいタブで開くと、別のデバイスにアクセスできます。

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_permissions_yet_choose_always_allow_on_an_approval_prompt_to_save_one = 保存した権限はありません。承認画面で「常に許可」を選ぶと保存できます。

# Context: application-owned interface text; do not translate paths or product names.
native-only_allow_once_is_available_for_this_request = このリクエストでは「今回のみ許可」だけを選択できます。

# Context: application-owned interface text; do not translate paths or product names.
native-large_file_preview_is_truncated_and_read_only = 大きなファイルのプレビューは省略され、読み取り専用です。

# Context: application-owned interface text; do not translate paths or product names.
native-zuse_finds_light_and_dark_variants_automatically = { -brand-name } がライトとダークのバリエーションを自動検出します。

# Context: application-owned interface text; do not translate paths or product names.
native-themes_colors_fonts_and_motion_for_this_app = このアプリのテーマ、色、フォント、視覚効果。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_your_system_or_pin_a_light_or_dark_scheme = システム設定に従うか、ライトまたはダークに固定します。

# Context: application-owned interface text; do not translate paths or product names.
native-capture_an_app_window_and_attach_it_to_a_chat = アプリのウィンドウを撮影してチャットに添付します。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_new_chats_start = 新しいチャットの開始方法を選択します。

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_computer_from_your_phone_a_browser_or_another_computer = スマートフォン、ブラウザー、別のコンピューターからこのコンピューターを使います。

# Context: application-owned interface text; do not translate paths or product names.
native-how_the_file_editor_saves_wraps_and_lists_files = ファイルエディターの保存、折り返し、一覧表示を設定します。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_when_zuse_alerts_you_about_agent_activity = エージェントの動作を { -brand-name } が通知するタイミングを選択します。

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_once_to_save_its_configuration = リレーを一度起動すると設定が保存されます。

# Context: application-owned interface text; do not translate paths or product names.
native-leave_both_fields_blank_to_resume_the_saved_relay = 両方の欄を空にすると保存済みのリレーを再開します。

# Context: application-owned interface text; do not translate paths or product names.
native-private_token_file_on_this_computer = このコンピューターの非公開トークンファイル。

# Context: application-owned interface text; do not translate paths or product names.
native-name_threads_with_the_session_agent = セッションのエージェントでスレッドに名前を付ける

# Context: application-owned interface text; do not translate paths or product names.
native-retry_thread_naming_settings = スレッドの命名設定を再読み込み

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_defaults_and_your_personal_app_preferences = ワークスペースの既定値と個人用アプリ設定。

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_a_newer_version_of_zuse = { -brand-name } の新しいバージョンを確認します。

# Context: application-owned interface text; do not translate paths or product names.
native-updates_itself_from_package_manager = { $manager } でインストールされています。{ -brand-name } は自動で更新され、brew upgrade も使えます。

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager = { $manager } でインストールされています。更新コマンド: { $command }

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager_steps = { -brand-name } は { $manager } でインストールされています。更新するには、ターミナルで { $command } を実行してください。新しいバージョンが届くまで数日かかることがあります。

# Context: application-owned interface text; do not translate paths or product names.
native-copy_update_command = コマンドをコピー

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on = 各プロバイダーのインストール、サインイン、使用中のサブスクリプションを確認します。

# Context: application-owned interface text; do not translate paths or product names.
native-only_workspace_administrators_can_manage_these_connections = これらの接続はワークスペース管理者のみ管理できます。

# Context: application-owned interface text; do not translate paths or product names.
native-connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat = カタログのツールを接続すると、エージェントがどのチャットでも使えます。

# Context: application-owned interface text; do not translate paths or product names.
native-applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace = チャットで初めてプラグインを使うときに適用されます。既存のプラグインセッションのワークスペースは維持されます。

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat = プラグインを使うと、エージェントがどのチャットでも普段のツールにアクセスできます。

# Context: application-owned interface text; do not translate paths or product names.
native-this_workspace_is_on_another_computer = このワークスペースは別のコンピューターにあります

# Context: application-owned interface text; do not translate paths or product names.
native-group_sessions_however_you_like = セッションを自由にグループ化

# Context: application-owned interface text; do not translate paths or product names.
native-choose_a_known_repository_or_enter_a_path_on_the_engine_host = 既存のリポジトリを選ぶか、エンジンのホスト上のパスを入力します。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_file_preview_editing_is_disabled = ファイルの一部をプレビュー · 編集は無効です

# Context: application-owned interface text; do not translate paths or product names.
native-choose_where_new_worktrees_are_created_on_this_computer_existing_threads_keep_th_3906f74d = このコンピューターで新しいワークツリーを作成する場所を選びます。既存のスレッドのフォルダーは維持されます。

# Context: application-owned interface text; do not translate paths or product names.
native-local_storage_for_new_agent_worktrees = 新しいエージェントのワークツリー用ローカルストレージ。

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_read_or_change_this_computer_s_worktree_location = 再接続して、このコンピューターのワークツリーの場所を確認・変更してください。

# Context: application-owned interface text; do not translate paths or product names.
native-this_folder_has_more_entries_enter_a_specific_path_to_open_it = このフォルダーには他にも項目があります。開くには具体的なパスを入力してください。

# Context: application-owned interface text; do not translate paths or product names.
native-remove_this_thread_from_the_workspace_this_cannot_be_undone_here_project_files_are_kept = このスレッドをワークスペースから削除しますか？ここでは元に戻せません。プロジェクトファイルは保持されます。

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_manage_this_thread = 再接続してこのスレッドを管理してください。

# Context: application-owned interface text; do not translate paths or product names.
native-this_thread_is_no_longer_in_the_workspace = このスレッドはワークスペースに存在しません。

# Context: application-owned interface text; do not translate paths or product names.
native-saved_variables_will_be_cleared = 保存した変数は消去されます。

# Context: application-owned interface text; do not translate paths or product names.
native-detailed_output_is_unavailable_for_this_result = この結果の詳細な出力は利用できません。

# Context: application-owned interface text; do not translate paths or product names.
native-embedded_pages_are_unavailable_in_this_browser_open_the_url_in_a_new_tab = このブラウザーでは埋め込みページを利用できません。URL を新しいタブで開いてください。

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_running_project_preview_above_or_enter_a_website_address = 上の実行中のプロジェクトプレビューを開くか、ウェブサイトのアドレスを入力してください。

# Context: application-owned interface text; do not translate paths or product names.
native-project_proxy_urls_are_local_to_the_execution_computer_use_a_published_url_from_f4d971d6 = プロジェクトのプロキシ URL は実行先コンピューター専用です。このブラウザーでは公開 URL を使ってください。

# Context: application-owned interface text; do not translate paths or product names.
native-this_permanently_removes_all_conversations_cloud_files_and_recovery_backups_for_cb2de551 = このチャットのすべての会話、クラウドファイル、復元用バックアップを完全に削除します。元に戻すことはできません。

# Context: application-owned interface text; do not translate paths or product names.
native-push_this_branch_first_blank_base_and_repository_use_hosted_defaults = まずこのブランチをプッシュしてください。ベースとリポジトリが空の場合はホスト側の既定値を使います。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_status_actions_are_unavailable = 状態が不完全なため、操作できません。

# Context: application-owned interface text; do not translate paths or product names.
native-save_local_edits_before_returning_to_your_controller = コントローラーに戻る前にローカルの編集を保存してください。

# Context: application-owned interface text; do not translate paths or product names.
native-this_reloads_the_tab_save_local_drafts_first = タブが再読み込みされます。先にローカルの下書きを保存してください。

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_the_app_animates = アプリのアニメーションを設定します。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_system_motion_preferences_keep_animations_still_or_allow_motion = システムの視覚効果設定に従うか、アニメーションを停止または許可します。

# Context: application-owned interface text; do not translate paths or product names.
native-keep_animations_still_while_the_app_is_out_of_focus = アプリにフォーカスがない間はアニメーションを停止します。

# Context: application-owned interface text; do not translate paths or product names.
native-usage_and_plan_information_reported_by_your_signed_in_agents = サインイン済みエージェントからの使用量とプラン情報。

# Context: application-owned interface text; do not translate paths or product names.
native-sign_in_to_an_agent_to_see_its_plan_and_usage_here = エージェントにサインインすると、ここにプランと使用量が表示されます。

# Context: application-owned interface text; do not translate paths or product names.
native-save_commands_for_this_project_and_run_them_in_the_selected_thread_s_checkout = このプロジェクトのコマンドを保存し、選択したスレッドのチェックアウトで実行します。

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_thread_in_a_project_to_manage_its_actions = プロジェクトのスレッドを開いてアクションを管理してください。

# Context: application-owned interface text; do not translate paths or product names.
native-commands_run_only_when_you_choose_run_or_when_enabled_for_new_worktrees = コマンドは「実行」を選ぶか、新しいワークツリー用に有効化した場合のみ実行されます。

# Context: application-owned interface text; do not translate paths or product names.
native-run_this_setup_command_when_a_new_worktree_is_created = 新しいワークツリーの作成時に、このセットアップコマンドを実行します。

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_actions_yet_add_a_command_or_import_one_below = 保存したアクションはありません。下でコマンドを追加またはインポートしてください。

# Context: application-owned interface text; do not translate paths or product names.
native-read_only_preview_restore_this_chat_to_continue_working = 読み取り専用のプレビューです。作業を続けるにはチャットを復元してください。

# Context: application-owned interface text; do not translate paths or product names.
native-usage_not_reported_for_this_account = このアカウントの使用量は報告されていません。

# Context: application-owned interface text; do not translate paths or product names.
native-recovered_drafts_review_chat_and_queue_before_restoring = 復元された下書き · 復元前にチャットとキューを確認

# Context: application-owned interface text; do not translate paths or product names.
native-choose_which_agent_and_model_automatically_name_new_threads_on_this_computer = このコンピューターで新しいスレッドを自動命名するエージェントとモデルを選びます。

# Context: application-owned interface text; do not translate paths or product names.
native-follow_the_thread_s_agent_or_choose_a_specific_model_this_does_not_change_your_chat_model = スレッドのエージェントに従うか、特定のモデルを選びます。チャットのモデルは変わりません。

# Context: application-owned interface text; do not translate paths or product names.
native-partial_snapshot_refresh_to_check_for_more_changes = スナップショットは一部のみです。更新して他の変更を確認してください。

# Context: application-owned interface text; do not translate paths or product names.
native-this_removes_the_saved_cloud_image_and_stops_its_storage_charges_existing_worksp_8658360a = 保存したクラウドイメージを削除し、そのストレージ料金を停止します。既存のワークスペース、会話、ファイルは保持されます。新しいワークスペースを開始する前に別のイメージをビルドしてください。

# Context: application-owned interface text; do not translate paths or product names.
native-undo = 元に戻す

# Context: application-owned interface text; do not translate paths or product names.
native-redo = やり直す

# Context: application-owned interface text; do not translate paths or product names.
native-cut = 切り取り

# Context: application-owned interface text; do not translate paths or product names.
native-paste = 貼り付け

# Context: application-owned interface text; do not translate paths or product names.
native-select_all = すべて選択

# Context: application-owned interface text; do not translate paths or product names.
native-hide_zuse = { -brand-name } を非表示

# Context: application-owned interface text; do not translate paths or product names.
native-hide_others = ほかを非表示

# Context: application-owned interface text; do not translate paths or product names.
native-show_all = すべて表示

# Context: application-owned interface text; do not translate paths or product names.
native-quit_zuse = { -brand-name } を終了

# Context: application-owned interface text; do not translate paths or product names.
native-minimize = 最小化

# Context: application-owned interface text; do not translate paths or product names.
native-zoom = 拡大

# Context: application-owned interface text; do not translate paths or product names.
native-close_window = ウィンドウを閉じる

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_system = 外観：システム

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_light = 外観：ライト

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_dark = 外観：ダーク

# Context: application-owned interface text; do not translate paths or product names.
native-services = サービス

# Context: application-owned interface text; do not translate paths or product names.
native-loading_diff = 差分を読み込み中

# Context: application-owned interface text; do not translate paths or product names.
native-merging = マージ中

# Context: application-owned interface text; do not translate paths or product names.
native-requirements = 要件

# Context: application-owned interface text; do not translate paths or product names.
native-load_more = さらに読み込む…

# Context: application-owned interface text; do not translate paths or product names.
native-discard_changes = 変更を破棄

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_updates = 更新を確認

# Context: application-owned interface text; do not translate paths or product names.
native-usage_appears_after_the_first_response = 最初の応答後に使用量が表示されます。

# Context: application-owned interface text; do not translate paths or product names.
native-agent_access = エージェントのアクセス

# Context: application-owned interface text; do not translate paths or product names.
native-delete_saved_image = 保存したイメージを削除しますか？

# Context: application-owned interface text; do not translate paths or product names.
native-previous_builds = 以前のビルド

# Context: application-owned interface text; do not translate paths or product names.
native-light = ライト

# Context: application-owned interface text; do not translate paths or product names.
native-dark = ダーク

# Context: application-owned interface text; do not translate paths or product names.
native-keyboard_shortcuts_for_the_browser_workspace = ブラウザーワークスペースのキーボードショートカット。

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e = 各プロバイダーのインストール、サインイン、使用中のサブスクリプションを確認します。

# Context: application-owned interface text; do not translate paths or product names.
native-your_zuse_account_and_the_tools_shared_across_your_agents = { -brand-name } アカウントとエージェント間で共有するツール。

# Context: application-owned interface text; do not translate paths or product names.
native-provider_accounts_plans_and_current_usage = プロバイダーのアカウント、プラン、現在の使用量。

# Context: application-owned interface text; do not translate paths or product names.
native-read_saved_conversations_or_restore_them_to_your_workspace = 保存した会話を読むか、ワークスペースに復元します。

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces_beta = クラウドワークスペース（ベータ）

# Context: application-owned interface text; do not translate paths or product names.
native-no_other_computers_yet = 他のコンピューターはまだありません

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces = クラウドワークスペース

# Context: application-owned interface text; do not translate paths or product names.
native-accounts_usage = アカウントと使用量

# Context: application-owned interface text; do not translate paths or product names.
native-connect_github_and_your_coding_agents_then_keep_work_running_when_this_app_is_closed = GitHub とコーディングエージェントを接続すると、アプリを閉じても作業を続けられます。

# Product name remains unchanged in every language.
-brand-name = Zuse

# Label, accessibility name and preview notice belong to the language control.
native-language_settings = { common-language }
    .aria-label = { common-language }
    .description = { common-draftNotice }

# Context: application-owned interface text.
native-partial_changes = スナップショットは一部のみです。一部の変更を読み込めませんでした。

# Context: application-owned interface text.
native-copy_checkout = チェックアウトコマンドをコピー

# Context: application-owned interface text.
native-base_conflicts = GitHub がベースブランチとの競合を報告しています。

# Context: application-owned interface text.
native-forked_from = 分岐元

# Context: application-owned interface text.
native-up = 上へ

# Context: application-owned interface text.
native-drop_to_mention = ドロップして参照

# Context: application-owned interface text.
native-in_home = ホーム内

# Context: application-owned interface text.
native-current = 現在

# Context: application-owned interface text.
native-agent_options = エージェントのオプション

# Context: new-chat landing screen and local account status.
native-what_build_today = 今日は何を作りましょうか？

# Context: new-chat landing screen and local account status.
native-what_build_in = { $name } で何を作りましょうか？

# Context: new-chat landing screen and local account status.
native-start_conversation_shortcut = Cmd/Ctrl N で会話を開始

# Context: new-chat landing screen and local account status.
native-archived_threads = アーカイブしたスレッド

# Context: new-chat landing screen and local account status.
native-no_matching_threads = 一致するスレッドはありません

# Context: new-chat landing screen and local account status.
native-try_title_project_branch = タイトル、プロジェクト、ブランチで検索

# Context: new-chat landing screen and local account status.
native-composer_placeholder = 何でもどうぞ…

# Context: new-chat landing screen and local account status.
native-agent_default = エージェントの既定値

# Context: new-chat landing screen and local account status.
native-reconnecting = エンジンに再接続中…

# Context: new-chat landing screen and local account status.
native-loading_account = アカウントを読み込み中…

# Context: new-chat landing screen and local account status.
native-account_unavailable = アカウントを利用できません

# Context: new-chat landing screen and local account status.
native-reconnect_account = このコンピューターを再接続して保存したアカウントセッションを読み込んでください。

# Context: new-chat landing screen and local account status.
native-local_workspace = ローカルワークスペース

# Context: new-chat landing screen and local account status.
native-no_messages_archived = このアーカイブしたチャットにメッセージはありません。

# Labels for conversation and composer keyboard commands.
native-shortcut_previous_message = 前の送信メッセージ
native-shortcut_next_message = 次の送信メッセージ
native-shortcut_queue_message = メッセージをキューに追加
native-shortcut_delete_line_start = 行頭まで削除
native-shortcut_delete_line_end = 行末まで削除
native-shortcut_delete_word = 前の単語を削除
native-shortcut_stop_agent = エージェントを停止（2回押す）
native-shortcut_show_shortcuts = キーボードショートカット
native-shortcut_sensitive_text = 機密テキストの表示／非表示を切り替え
native-shortcut_find_in_chat = チャット内を検索
native-shortcut_model_picker = モデル選択を開く
native-shortcut_reasoning = 推論の強度を切り替え
native-shortcut_fast_mode = 高速モードを切り替え
native-shortcut_tool_details = ツールの詳細を展開／折りたたみ
native-shortcut_task_list = タスクリストを切り替え
native-shortcut_stop_background = バックグラウンドタスクを停止
native-shortcut_yank = 削除したテキストを貼り付け
native-shortcut_yank_pop = 削除したテキストを切り替え
native-shortcut_stash = 下書きを保存して退避
native-shortcut_history = 送信メッセージを検索

# Context: composer add menu and plan mode toggle.
native-composer_add_to_message = メッセージに追加

# Context: composer add menu and plan mode toggle.
native-composer_attach_images = 画像を添付

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_description = ファイルを変更せずに調査して提案します。

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_unavailable = このエージェントでは利用できません

# Context: composer add menu and plan mode toggle.
native-composer_plan_chip = プラン

# Context: composer add menu and plan mode toggle.
native-composer_cloud_plan_unavailable = プランモードはクラウドでの起動には使用できません。開始する前にオフにしてください。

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
native-whats_new_summary = 新機能 { $added } · 更新 { $changed } · 修正 { $fixed }

# Context: "What's new" dialog primary button; closes it and hides the sidebar card for this version.
native-whats_new_got_it = OK

# Context: "What's new" dialog footer link to the website changelog with every release.
native-whats_new_all_releases = すべてのリリース

# Context: "What's new" dialog footer button; opens this release's full notes on the website changelog.
native-whats_new_full_release = リリースノート全文

# Context: "What's new" dialog footer, shows the next newer release.
native-whats_new_next = 次へ

# Context: "What's new" dialog footer, accessible label for the button showing the previous (older) release.
native-whats_new_previous = 前へ

# Context: "What's new" dialog, link to the rest of a release's notes. $count (number): changes not listed.
native-whats_new_more_plural =
    { $count ->
        [one] ほか 1 件の変更
       *[other] ほか { $count } 件の変更
    }

# Context: tooltip on the close button of the sidebar "What's new" card.
native-whats_new_dismiss = 閉じる

# Context: accessible label of the sidebar "What's new" card. $version (string): release version.
native-whats_new_open = Zuse { $version } の新機能を開く

# Context: app menu item under "Check for Updates", opens the release notes dialog for this version.
native-whats_new_menu = 新機能





# Context: composer tray, Background work row: running subagents. $count (number).
native-background_work_agents_plural =
    { $count ->
        [one] エージェント 1 件
       *[other] エージェント { $count } 件
    }

# Context: composer tray, Background work row: running background processes. $count (number).
native-background_work_tasks_plural =
    { $count ->
        [one] タスク 1 件
       *[other] タスク { $count } 件
    }

# Context: composer tray, accessible label of the Background work row while collapsed.
native-background_work_expand = バックグラウンド処理を表示

# Context: composer tray, accessible label of the Background work row while expanded.
native-background_work_collapse = バックグラウンド処理を隠す

# Context: composer tray, accessible label of a running subagent row; opens its transcript.
native-background_work_open_agent = エージェントを開く

# Context: composer, caption under an attached context card's title (for example a pull request under review).
native-context_for_message = このメッセージのコンテキスト

# Context: Settings, Storage: line under the page title.
native-storage_description = このコンピュータに Zuse が保存しているものを確認し、不要なものを削除します。

# Context: Settings, Storage: heading over what Zuse keeps on disk. $size (string): total, e.g. 9.2 GB.
native-storage_used = Zuse の使用量: { $size }

# Context: Settings, Storage: under the heading. $size (string): free space on the disk.
native-storage_free = このディスクの空き容量: { $size }

# Context: Settings, Storage: under the Worktrees row.
native-storage_worktrees_detail = アーカイブしていないチャットのフォルダ

# Context: Settings, Storage: row for files saved from archived chats.
native-storage_archives = アーカイブしたファイル

# Context: Settings, Storage: under that row.
native-storage_archives_detail = アーカイブしたチャットから保存した、Git にないファイル

# Context: Settings, Storage: row for the saved starting point of each chat's latest turn.
native-storage_turns = 最新の変更

# Context: Settings, Storage: under that row.
native-storage_turns_detail = 変更を表示するための、各チャットの最新ターン開始時の状態

# Context: Settings, Storage: row for the conversations themselves.
native-storage_chats = チャット

# Context: Settings, Storage: under that row.
native-storage_chats_detail = メッセージとチャット履歴

# Context: Settings, Storage: heading of the automatic cleanup card.
native-storage_cleanup = 自動クリーンアップ

# Context: Settings, Storage: label of the age menu.
native-storage_limit = アーカイブしたチャットの大きなファイルを削除

# Context: Settings, Storage: under the age menu's label.
native-storage_limit_detail = チャット、コード、小さなファイルは残ります。リポジトリのコピーとデータベースは自動では削除されません。

# Context: Settings, Storage: age menu, off.
native-storage_never = しない

# Context: Settings, Storage: age menu. $count (number): days after the chat was archived.
native-storage_days_plural =
    { $count ->
       *[other] { $count } 日後
    }

# Context: Settings, Storage: heading over the list of archives with large files.
native-storage_large = アーカイブしたチャットの大きなファイル

# Context: Settings, Storage: under that heading.
native-storage_large_detail = 削除しない限り、チャットを復元すると元に戻ります。

# Context: Settings, Storage: shown instead of the list.
native-storage_empty = アーカイブしたチャットに大きなファイルはありません。

# Context: Settings, Storage: title of an archive whose chat is not known.
native-storage_unknown = 不明なチャット

# Context: Settings, Storage: button removing every listed large file.
native-storage_remove_all = すべて削除

# Context: Settings, Storage: button removing one file, or an archive's files.
native-storage_remove = 削除

# Context: Settings, Storage: button showing more archives.
native-storage_show_more = さらに表示

# Context: Settings, Storage: dialog title. $size (string): what will be freed.
native-storage_confirm = { $size } のファイルを削除しますか？

# Context: Settings, Storage: dialog text.
native-storage_confirm_body = 元に戻すことはできません。チャット、コード、小さなファイルは残ります。

# Context: Settings, Storage: dialog warning for repository copies and databases.
native-storage_confirm_work = ほかに保存されていない作業が含まれている可能性があります。

# Context: Settings, Storage: dialog title when choosing an age limit.
native-storage_confirm_limit = 大きなファイルを自動で削除しますか？

# Context: Settings, Storage: dialog text. $size (string): what is removed right away.
native-storage_confirm_limit_now = 今すぐ { $size } を削除し、以降もアーカイブがこの日数に達すると削除します。削除したファイルは元に戻せません。チャット、コード、小さなファイルは残ります。

# Context: menu of Zuse's icon in the macOS menu bar or the Windows or Linux tray.
# Heading over the chats and Interns waiting for the user's answer or approval.
native-tray_needs_you = 対応が必要

# Context: tray menu, heading over the chats whose agent is running.
native-tray_working = 作業中

# Context: tray menu, heading over the chats used last.
native-tray_recent = 最近

# Context: tray menu, last row under a heading, opens Zuse. $count (number): chats left out.
native-tray_more_plural =
    { $count ->
        [one] ほか 1 件…
       *[other] ほか { $count } 件…
    }

# Context: tray menu, a chat that has no title yet.
native-tray_untitled_chat = 無題のチャット

# Context: tray menu, captures the window in front and adds it to a chat.
native-tray_capture_appshot = アプリのスクリーンショットを撮る…

# Context: tray menu while Appshots are turned off, opens their settings.
native-tray_set_up_appshots = アプリのスクリーンショットを設定…

# Context: tray menu, shows Zuse's window.
native-tray_open_zuse = { -brand-name } を開く

# Context: notification shown once, when the last window closes and Zuse stays in the tray.
native-tray_still_running = { -brand-name } は実行中です

# Context: text of the same notification.
native-tray_still_running_body = エージェントは作業を続けます。トレイのアイコンから { -brand-name } を開くか終了できます。

# Context: Settings, Storage: kind of file, an application.
native-storage_app = アプリ

# Context: Settings, Storage: kind of file.
native-storage_installer = インストーラ

# Context: Settings, Storage: kind of file.
native-storage_test_results = テスト結果

# Context: Settings, Storage: kind of file, a code library bundle.
native-storage_framework = フレームワーク

# Context: Settings, Storage: kind of file, such as a zip.
native-storage_compressed = 圧縮ファイル

# Context: Settings, Storage: kind of folder, a Git repository.
native-storage_repository = リポジトリのコピー

# Context: Settings, Storage: kind of file.
native-storage_database = データベース

# Context: Settings, Storage: kind of file, anything else.
native-storage_file = ファイル

# Context: Settings, Storage: while sizes are read.
native-storage_measuring = 計測中…

# Context: Settings, Storage: the selected computer runs an older version.
native-storage_outdated = ストレージを表示するには、このコンピュータの Zuse を更新してください。

# Context: Settings, General: switch that covers sensitive text on screen.
native-hide_sensitive_text = 機密テキストを隠す

# Context: Settings, General: under that switch.
native-hide_sensitive_text_detail = 画面を共有または録画している間、キー、パスワード、メールアドレス、IP アドレス、金額を隠します。コピーと送信には元のテキストが使われます。

# Context: tooltip of the button in the window's corner while that switch is on. It turns the switch off.
native-show_sensitive_text = 機密テキストを表示

# Context: in the middle of a window that is covered as a whole while that switch is on, above the button that turns the switch off.
native-window_covered = 機密テキストを隠している間、このウィンドウは覆われます。

native-compact_idle_group = 長いチャット

native-compact_idle = Claude の長いチャットを圧縮

native-compact_idle_detail = しばらく間が空くと、Claude は長いチャットを読み直す必要があり、時間がかかってプランの使用量も増えます。圧縮するとチャットが要約に置き換わります。圧縮にもプランの使用量が少しかかります。

native-compact_idle_on_return = 戻ったとき

native-compact_idle_before_expiry = キャッシュの期限が切れる前

native-compact_idle_never = しない

native-compact_idle_on_return_detail = Claude のキャッシュからチャットが消えると、入力欄に「圧縮」が表示されます。

native-compact_idle_before_expiry_detail = キャッシュの期限が切れる少し前に、使われていないチャットを Zuse が圧縮します。最後のターンから、サブスクリプションでは約 1 時間、API キーでは 5 分です。

native-compact_offer = 圧縮

native-compact_confirm = このチャットを圧縮しますか？

native-compact_confirm_detail = Claude のキャッシュに残っていないため、次のメッセージで全体を読み直すことになります。圧縮すると Claude は要約だけを保持し、プランの使用量を少し消費します。メッセージはここに残ります。

native-keep_awake_group = スリープ

native-keep_awake = このコンピューターをスリープさせない

native-keep_awake_detail = チャットの作業中はスリープしません。画面は消えることがあります。ふたを閉じたり、スリープを選んだりするとスリープします。

native-keep_awake_plugged_in = 電源に接続中のみ

native-keep_awake_always = 常に

native-keep_awake_never = しない

native-keep_awake_for_chat = 「{ $chat }」のためスリープしません

native-keep_awake_for_chats_plural =
    { $count ->
       *[other] { $count } 件のチャットのためスリープしません
    }

native-keep_awake_elsewhere = 別のワークスペースのチャットのためスリープしません

native-keep_awake_on_battery = チャットが作業中ですが、このコンピューターはバッテリーで動作しているため、スリープすることがあります。

native-keep_awake_no_login_session = ここでは使えません。Linux ではログインセッション内でのみ使えますが、Zuse はセッションなしで動作しています。

native-keep_awake_unsupported = ここでは使えません。このコンピューターのシステムは対応していません。

native-keep_awake_this_computer = このコンピューターはスリープしません

native-keep_awake_computer = { $computer } はスリープしません

native-keep_awake_computers_plural =
    { $count ->
       *[other] { $count } 台のコンピューターはスリープしません
    }

native-keep_awake_when = スリープさせない

native-keep_awake_when_detail = チャットの作業中はスリープしません。ふたを閉じるとスリープします。

native-keep_awake_also_on_battery = バッテリー使用時も

native-keep_awake_also_on_battery_detail = 電源がなくてもスリープしません。バッテリーの減りは早くなります。

native-keep_awake_can_sleep = このコンピューターはスリープできます

native-keep_awake_computer_can_sleep = { $computer } はスリープできます

# Context: Approval card, a short button next to "Allow once": allow it for the whole chat.
native-permission_this_chat = このチャット

# Context: Approval card, a short button next to "Allow once": allow it in the whole project from now on.
native-permission_always = 常に許可

# Context: Approval card, tooltip of the picker; quotes the two buttons.
native-permission_scope_tip = 「このチャット」と「常に許可」の対象

# Context: Chat, an MCP server's view: button that agrees to what an MCP server's view asks.
native-mcp_app_allow = 許可

# Context: Chat, an MCP server's view: button that agrees, and to the same tool again while this view is open.
native-mcp_app_always = ここでは常に許可

# Context: Chat, an MCP server's view: button that refuses what an MCP server's view asks.
native-mcp_app_deny = 許可しない

# Context: Chat, an MCP server's view: question above the tool's arguments. $tool is the tool's name, $server the MCP server's.
native-mcp_app_run_tool = このビューが { $server } の「{ $tool }」を実行することを許可しますか？

# Context: Chat, an MCP server's view: question above a web address.
native-mcp_app_open_link = このリンクを開きますか？

# Context: Chat, an MCP server's view: question above the message. $server is the MCP server's name.
native-mcp_app_send_message = { $server } からのこのメッセージをチャットに送信しますか？

# Context: Chat, an MCP server's view: question above a file name.
native-mcp_app_save_file = このファイルを保存しますか？

# Context: Chat, an MCP server's view: button.
native-mcp_app_full_screen = 全画面表示

# Context: Chat, an MCP server's view: button.
native-mcp_app_exit_full_screen = 全画面表示を終了

# Context: Chat, an MCP server's view: chip: the view can no longer reach its server.
native-mcp_app_ended = オフライン

# Context: Chat, an MCP server's view: tooltip of the chip.
native-mcp_app_ended_detail = エージェントのセッションは終了しました。これは最後の結果です。

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_loading = ビューを読み込み中…

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_waiting = 接続を待っています…

# Context: Chat, an MCP server's view: in place of the view, when the tool had no plain result.
native-mcp_app_failed = このビューを表示できませんでした。

# Context: Chat, an MCP server's view: above the tool's plain result.
native-mcp_app_failed_result = このビューを表示できませんでした。ツールの結果を表示します。

# Context: Chat, an MCP server's view: button that loads the view again.
native-mcp_app_retry = 再試行
# Context: Shown on an agent's question when its answer could not leave: the chat's computer is not connected. The answer is kept.
native-question_not_connected = 接続されていないため、回答は送信されませんでした。

# Context: Prompt links. Notice: an opened prompt link carries no text.
native-prompt_link_no_prompt = このリンクにはプロンプトがありません。

# Context: Prompt links. Notice: an opened prompt link's text is over the limit.
native-prompt_link_too_long = リンクのプロンプトが 8,000 文字を超えています。

# Context: Prompt links. Notice: every character of an opened prompt link was invisible.
native-prompt_link_only_hidden = リンクのプロンプトに見える文字がありません。

# Context: Prompt links. Notice: an opened prompt link's repository isn't an address.
native-prompt_link_bad_repository = リンクのリポジトリを読み取れません。

# Context: Prompt links. Notice: the new chat for a prompt link couldn't open.
native-prompt_link_no_chat = リンク用の新しいチャットを開けませんでした。

# Context: Prompt links. Button on a message you sent: copies a link that opens Zuse with this message written.
native-prompt_link_copy = プロンプトのリンクをコピー

# Context: Prompt links. Notice after copying a prompt link.
native-prompt_link_copied = プロンプトのリンクをコピーしました

# Context: Prompt links. Notice after copying a prompt link of a message that also has attachments.
native-prompt_link_copied_text = ファイルとメモを除いてリンクをコピーしました

# Context: Prompt links. Notice: the text can't be a prompt link.
native-prompt_link_copy_too_long = 8,000 文字を超えるためリンクにできません。

# Context: Prompt links. Notice: nothing visible to put in a prompt link.
native-prompt_link_copy_empty = リンクにするテキストがありません。

# Context: Prompt links. Dialog title: a prompt from a link, shown before it becomes a draft.
native-prompt_link_review_title = 先にこのプロンプトを確認してください

# Context: Prompt links. Dialog text under "Check this prompt first".
native-prompt_link_review_body = リンクから届いたものです。あなたが送信するまで何も送られません。

# Context: Prompt links. Dialog title: a prompt link opened while the new chat already has a draft.
native-prompt_link_draft_title = 未送信の下書きがあります

# Context: Prompt links. Dialog text under "You have an unsent draft".
native-prompt_link_draft_body = このリンクのプロンプトを下に追加するか、文章を置き換えます。

# Context: Prompt links. Dialog warning. $count (number): characters removed from the prompt.
native-prompt_link_hidden_plural =
    { $count ->
        [one] 見えない文字を 1 個削除しました。
       *[other] 見えない文字を { $count } 個削除しました。
    }

# Context: Prompt links. Dialog warning: the prompt has long web addresses.
native-prompt_link_addresses = メッセージ欄では Web アドレスが短く表示されます。ここではすべて表示しています。

# Context: Prompt links. Dialog button: put the prompt below the draft.
native-prompt_link_add = 下書きに追加

# Context: Prompt links. Dialog button: put the prompt in place of the draft's text.
native-prompt_link_replace = 文章を置き換える

# Context: Prompt links. Dialog button: write the prompt into a new chat.
native-prompt_link_use = プロンプトを使う

# Context: Prompt links. Notice. $name (text): the agent or model a prompt link asked for.
native-prompt_link_unavailable = { $name } は使えないため既定を使います

# Context: Settings, Voice: page subtitle.
native-dictation_about = 入力する代わりに話します。

# Context: Settings, Voice: label of the choice of who turns speech into text.
native-dictation_listener = 文字起こしの方法

# Context: A choice under "Transcribe with": the speech recognition built into macOS.
native-dictation_system = Appleの音声認識

# Context: Under "Apple speech recognition".
native-dictation_system_note = 音声はこのMacの外に出ません。

# Context: A choice under "Transcribe with": Zuse’s own speech model.
native-dictation_local = このコンピューター

# Context: Under "This computer".
native-dictation_local_note = 高速、14言語。音声はこのコンピューターの外に出ません。

# Context: A choice under "Transcribe with": a slower speech model that knows about 100 languages.
native-dictation_multilingual = このコンピューター（多言語）

# Context: Under "This computer, more languages".
native-dictation_multilingual_note = 低速、約100言語。音声はこのコンピューターの外に出ません。

# Context: Under the choice "Codex".
native-dictation_codex_note = Codexのサインインを使って音声をOpenAIに送信します。

# Context: Settings, Voice: Codex was chosen but nobody is signed in to it on this computer.
native-dictation_codex_missing = 使うには「エージェント」でCodexにサインインしてください。

# Context: Settings, Voice: row about the downloaded speech model.
native-dictation_model = 音声モデル

# Context: Settings, Voice: how large the downloaded speech model is.
native-dictation_model_size = このコンピューターで{ $size }を使用

# Context: Settings, Voice: the speech model has to be downloaded before dictating.
native-dictation_model_missing = 必要なのは一度だけ。以降はオフラインで使えます。

# Context: Card above the microphone before the first dictation.
native-dictation_setup_title = このコンピューターで音声入力

# Context: Card above the microphone before the first dictation.
native-dictation_setup_body = 一度ダウンロードすればオフラインで使えます。話した内容はこのコンピューターの外に出ません。

# Context: Button that downloads the speech model.
native-dictation_download = { $size }をダウンロード

# Context: Button that lets macOS download its own speech model.
native-dictation_download_system = ダウンロード

# Context: Button that opens the other ways to dictate in Settings.
native-dictation_other = その他のオプション

# Context: While the speech model downloads.
native-dictation_downloading = 音声モデルをダウンロード中

# Context: While macOS downloads its own speech model and gives no size.
native-dictation_downloading_note = 数分かかることがあります。

# Context: How much of the speech model has arrived, such as "120 MB of 335 MB".
native-dictation_progress = { $received } / { $total }

# Context: The download arrived and its checksum is compared.
native-dictation_checking = ダウンロードを確認中…

# Context: Heading of the card above the microphone once the speech model is there.
native-dictation_ready_title = 音声入力の準備ができました

# Context: The speech model is ready and the card above the microphone is still open.
native-dictation_ready = マイクを押して話してください。

# Context: The card above the microphone when the person had turned dictation off.
native-dictation_off = 音声入力はオフです

# Context: Under "Dictation is off".
native-dictation_off_body = オンにすると、入力する代わりに話せます。

# Context: Button that turns dictation on again.
native-dictation_turn_on = オンにする

# Context: Heading of the card above the microphone when the speech model could not be downloaded.
native-dictation_failed_title = ダウンロードが完了しませんでした

# Context: The speech model download failed.
native-dictation_problem_connection = 接続を確認して、もう一度お試しください。

# Context: The speech model download failed.
native-dictation_problem_disk = ディスクの空き容量が足りません。

# Context: The speech model download failed its checksum.
native-dictation_problem_checksum = ファイルが破損しています。もう一度ダウンロードしてください。

# Context: The speech model download failed.
native-dictation_problem_other = 音声モデルを保存できませんでした。もう一度お試しください。

# Context: Heading of the card above the microphone on a computer that can't run the speech model.
native-dictation_none_title = Codexで音声入力

# Context: Nothing on this computer can turn speech into text.
native-dictation_none = このコンピューターでは音声モデルを実行できません。代わりに「エージェント」でCodexにサインインしてください。

# Context: Heading of the card above the microphone when this computer's Zuse is too old.
native-dictation_outdated_title = Zuseの更新が必要です

# Context: The app is newer than the Zuse running on this computer.
native-dictation_outdated = アカウントなしで音声入力するには、このコンピューターのZuseを更新してください。

# Context: Settings, Voice: how the microphone in the message box works.
native-dictation_how = メッセージ欄のマイクを押して話します。もう一度押すとテキストが追加されます。話す間だけ押し続けることもできます。

# Context: Settings, Voice: below the name of the dictation shortcut.
native-dictation_shortcut = 押すたびに開始と停止。話す間だけ押し続けることもできます。

# Context: Settings, Voice: title above the person's own list of words.
native-dictation_words = 単語リスト

# Context: Settings, Voice: what the list of words is for.
native-dictation_words_about = 音声入力で正しく書きたい名前や用語です。同じ発音の単語も直します。

# Context: Settings, Voice: placeholder for a new word. Tokio is a programming library; keep it.
native-dictation_word_write = 単語を追加（例: Tokio）

# Context: Settings, Voice: placeholder for what dictation writes instead of the word.
native-dictation_word_heard = 聞こえ方（任意）

# Context: Settings, Voice: label of the button that removes a word from the list.
native-dictation_word_remove = { $word } を削除

# Context: Stands in for the computer’s name, in the middle of a sentence.
native-dictation_your_computer = お使いのコンピューター

# Context: Web, Settings, Voice: where dictated audio goes.
native-dictation_web_note = 音声は{ $computer }にだけ送られます。

# Context: Web, Settings, Voice: under the choice named after the computer.
native-dictation_web_local_note = 高速、14言語。音声は{ $computer }にだけ送られます。

# Context: Web: a slower speech model on the named computer.
native-dictation_web_multilingual = { $computer }（多言語）

# Context: Web, Settings, Voice: under the slower model.
native-dictation_web_multilingual_note = 低速、約100言語。音声は{ $computer }にだけ送られます。

# Context: Web, Settings, Voice: under the choice "Codex".
native-dictation_web_codex_note = { $computer }がCodexのサインインを使って音声をOpenAIに送信します。

# Context: Web: title of the card above the microphone before the first dictation.
native-dictation_web_setup_title = { $computer }で音声入力

# Context: Web: card above the microphone before the first dictation.
native-dictation_web_setup = 一度ダウンロードすればオフラインで使えます。音声は{ $computer }にだけ送られます。

# Context: Web: the speech model is ready and the card above the microphone is still open.
native-dictation_web_ready = マイクを選択して話してください。

# Context: Web: the browser app is newer than the Zuse on the computer.
native-dictation_web_outdated = ここで音声入力するには、{ $computer }のZuseを更新してください。

# Context: Web: nothing on the computer can turn speech into text.
native-dictation_web_none = { $computer }では音声モデルを実行できません。そこでCodexにサインインすると音声入力できます。

# Context: Web, Settings, Voice: how large the downloaded speech model is.
native-dictation_web_model_size = { $computer }で{ $size }を使用

# Context: Web, Settings, Voice: how the microphone works.
native-dictation_web_how = メッセージ欄のマイクを選択して話します。もう一度選択するとテキストがメッセージに追加されます。

# Context: The microphone button at rest.
native-dictation_start = 音声入力

# Context: Web: the browser opens the microphone.
native-dictation_web_opening = マイクを準備中…

# Context: The microphone button while listening.
native-dictation_stop = 停止してテキストを追加

# Context: Web: the microphone button while the computer transcribes.
native-dictation_web_cancel = 文字起こし中です。選択するとキャンセルします。

# Context: Web: the recording had no words.
native-dictation_web_no_speech = 音声が聞き取れませんでした。

# Context: Web: the person or browser refused the microphone.
native-dictation_web_denied = ブラウザーでこのサイトのマイクを許可してから、もう一度お試しください。

# Context: Web: the device has no microphone.
native-dictation_web_no_microphone = マイクが見つかりません。

# Context: Web: the microphone could not be opened.
native-dictation_web_microphone_failed = マイクを開けませんでした。もう一度お試しください。

# Context: Web: the page was opened over plain HTTP.
native-dictation_web_insecure = マイクを使えるのは、HTTPSで開いた場合か、そのコンピューター自体で開いた場合だけです。

# Context: Web: the transcription failed without a reason.
native-dictation_web_failed = 音声入力できませんでした。メッセージは変更されていません。

# Context: Settings switch: underline misspelled words in the message composer.
native-spelling_check = スペルチェック

# Context: Settings: what the spelling switch does on desktop.
native-spelling_check_detail = メッセージ内のスペルミスの英単語に下線を引きます。右クリックすると候補が表示されます。コード、パス、コマンドは対象外です。

# Context: Settings switch: fix typos while typing.
native-spelling_auto_correct = 自動修正

# Context: Settings: what the auto-correct switch does on desktop.
native-spelling_auto_correct_detail = 単語を入力し終えると、よくある英語の入力ミスを修正します。元に戻すと、入力した内容に戻ります。

# Context: Settings: the person's own dictionary.
native-spelling_words = 追加した単語

# Context: Settings: what being in the person's own dictionary means.
native-spelling_words_detail = 下線も修正も行いません。

# Context: Right-click menu of a misspelled word: accept it from now on.
native-spelling_add_word = 辞書に追加

# Context: Right-click menu of a misspelled word nothing is close to.
native-spelling_no_suggestions = 候補なし

# Context: Web settings: the browser itself checks the spelling.
native-spelling_check_web_detail = メッセージ内のスペルミスにブラウザーで下線を引きます。

# Context: Web settings: the browser or touch keyboard itself corrects.
native-spelling_auto_correct_web_detail = メッセージ内の入力ミスをブラウザーまたはキーボードで修正します。

# Context: Settings, before the dictionary is downloaded: what spelling does and that it needs a download, offered by the button beside it.
native-spelling_install_detail = メッセージ内のスペルミスの英単語に下線を引き、入力ミスを修正します。辞書が必要です。メッセージはこのコンピューター上でチェックされます。

# Context: Settings: the spelling dictionary is being downloaded.
native-spelling_downloading = 辞書をダウンロード中…

# Context: Settings: saving the downloaded spelling dictionary failed.
native-spelling_download_failed = 辞書を保存できませんでした。もう一度お試しください。

# Context: Settings: the downloaded dictionary, with a button to remove it.
native-spelling_dictionary = 英語辞書

# Context: Settings: the space the dictionary takes, such as 1 MB, and where checking happens.
native-spelling_dictionary_detail = サイズは{ $size }です。メッセージはこのコンピューター上でチェックされます。
