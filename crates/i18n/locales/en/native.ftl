# Rust application interface text. Preserve paths, commands and product names.
# Non-English additions are drafts until native-speaker screen review.

native-about_zuse = About { -brand-name }

native-app_updates = App updates

# GitHub code-review requests; use the established Git terminology.
native-pull_requests = Pull requests

native-all_pull_requests = All pull requests

native-open_repository = Open repository

native-this_device = This device

native-refresh_pull_requests = Refresh pull requests

native-pull_requests_to_show = Pull requests to show

native-loading_pull_requests = Loading pull requests

native-clear_search = Clear search

native-add_comment = Add comment

native-posting_comment = Posting comment

native-choose_folder = Choose folder…

native-no_repository_selected = No repository selected

native-loading_history = Loading history…

# Locating a local Git checkout directory; unrelated to payment checkout.
native-finding_a_checkout = Finding a checkout…

native-add_project_on_this_device = Add project on this device

native-set_up_dictation = Set up dictation

native-none = None

native-settings_sections = Settings sections

# Drag target that removes a conversation from pinned items, without deleting it.
native-drop_here_to_unpin = Drop here to unpin

native-later = Later

# Start a conversation without reusing the existing chat history.
native-start_fresh = Start fresh

# Start a new conversation from this conversation’s history; unrelated to a repository fork.
native-fork_chat = Fork chat

# Context: transcript, tooltip of the pencil under a message you sent: the chat goes back to before it, and its text returns to the message box.
native-edit_from_here = Edit from here

# Context: dialog title before going back to an earlier message.
native-rewind_title = Edit from here?

# Context: same dialog.
native-rewind_body = The chat and its agent go back to just before this message. You can undo that until you send something new.

# Context: same dialog, when the agent is working.
native-rewind_stops_work = The agent is still working. It will stop.

# Context: same dialog, heading of a list of files. $count (number).
native-rewind_files_changed_plural =
    { $count ->
        [one] 1 file changed since then
       *[other] { $count } files changed since then
    }

# Context: same dialog, last line of that list. $count (number): files not named.
native-rewind_more_files_plural =
    { $count ->
        [one] and 1 more
       *[other] and { $count } more
    }

# Context: same dialog, under the list of files.
native-rewind_files_note = Putting them back also undoes your own edits. Commits, pushes and anything outside this folder stay.

# Context: same dialog, button: go back and leave the files as they are now.
native-rewind_keep_files = Keep files

# Context: same dialog, button: go back and return the files to how they were before the message.
native-rewind_put_back = Put files back

# Context: same dialog, button when files stay as they are.
native-rewind_go_back = Go back

# Context: same dialog, why files can't be put back.
native-rewind_files_no_worktree = Your files stay as they are now. Zuse can put them back only in a worktree.

# Context: same dialog, why files can't be put back.
native-rewind_files_shared = Your files stay as they are now, because another chat uses this worktree.

# Context: same dialog, why files can't be put back. A Git merge or rebase stopped at conflicts.
native-rewind_files_conflicts = Your files stay as they are now, because a merge or rebase isn't finished.

# Context: same dialog, why files can't be put back.
native-rewind_files_no_copy = Your files stay as they are now. Zuse has no copy of them from before this message.

# Context: composer tray, next to Undo. $count (number): sent messages removed from the chat.
native-rewind_went_back_plural =
    { $count ->
        [one] Went back 1 message
       *[other] Went back { $count } messages
    }

# Context: composer tray, after "Went back 1 message": the files were put back as well.
native-rewind_files_too = Files were put back too

# Context: notice after going back or undoing it. $names (string): file paths.
native-rewind_files_left = Left as they were: { $names }

# Context: notice when an agent chat could not go back to an earlier message. $error (string): why.
native-rewind_failed = Couldn't go back: { $error }

# Context: notice when going back could not be undone. $error (string): why.
native-rewind_undo_failed = Couldn't undo: { $error }

native-preview_generated_image = Preview generated image

native-loading_generated_image = Loading generated image…

native-generated_image_unavailable = Generated image unavailable

native-loading_saved_conversation = Loading saved conversation…

native-notice = Notice

native-voice_unavailable = Voice unavailable

native-type_on_device = Type on device…

native-checking_this_host = Checking this host…

native-allow_agents_to_control_devices = Allow agents to control devices

native-allow_agent_control = Allow agent control

native-preparing_device = Preparing device…

native-pull_request_sections = Pull request sections

native-open_review_comment_on_github = Open review comment on GitHub

native-or_enter_a_website_address = Or enter a website address

native-enter_a_website_address = Enter a website address

native-go_to_address = Go to address

native-opens_in_your_default_browser = Opens in your default browser

native-unarchive_thread = Unarchive thread

native-loading_permissions = Loading permissions…

native-deny_this_action = Deny this action

# Authorize the pending agent action for the current conversation only.
native-allow_for_this_chat = Allow for this chat

native-always_allow_in_this_project = Always allow in this project

native-saved_permission_rules = Saved permission rules…

native-saved_permission_rules_c6bd67ad = Saved permission rules

native-refresh_saved_chat_choices = Refresh saved chat choices

native-dictation = Dictation

native-microphone = Microphone

native-shortcut = Shortcut

native-voice = Voice

native-fuzzy_workspace_file_results = Fuzzy workspace file results

native-showing_the_first_200_matches = Showing the first 200 matches

native-workspace_file_tree = Workspace file tree

native-workspace_files = Workspace files

native-refresh_now = Refresh now

native-refresh_workspace_files_now = Refresh workspace files now

native-keep_open = Keep Open

native-keep_editing = Keep Editing

native-reload_from_disk = Reload from Disk

native-discard_reload = Discard & Reload

native-open_links_in_zuse = Open links in { -brand-name }

native-conversation_width = Conversation width

native-background_zoom = Background zoom

# Apply a pending change in the current settings or editing panel.
native-apply = Apply

native-close_background_adjustment = Close background adjustment

native-imported = Imported

native-linked = Linked

native-accent_color = Accent color

native-match_wallpaper_colors = Match wallpaper colors

native-glass = Glass

native-new_thread_background = New thread background

native-wallpaper_folder = Wallpaper folder

native-background_effect = Background effect

native-check_permissions_again = Check permissions again

native-appshots = Appshots

native-capture = Capture

native-rename_device = Rename device

native-other_devices = Other devices

native-autosave = Autosave

native-autosave_delay = Autosave delay

native-show_hidden_and_ignored_files = Show hidden and ignored files

native-session_sounds = Session sounds

native-task_completed = Task completed

native-input_required = Input required

native-errors_and_disconnections = Errors and disconnections

native-desktop_notifications = Desktop notifications

native-agent_updates = Agent updates

native-only_when_in_the_background = Only when in the background

native-relay = Relay

native-start_when_zuse_opens = Start when { -brand-name } opens

native-start_relay_when_zuse_opens = Start relay when { -brand-name } opens

native-relay_url = Relay URL

native-host_credential = Host credential

native-thread_naming = Thread naming

# Context: Git panel: button beside a wand; a model writes the commit message, or the pull request's title and description.
native-git_write = Write

# Context: Git panel: tooltip of the button that writes a commit message from the staged changes.
native-git_write_commit = Write a message from the staged changes

# Context: Git panel: the same button when nothing is staged.
native-git_write_stage_first = Stage changes to write a message

# Context: Git panel, Create pull request: tooltip of the button that writes both fields.
native-git_write_pull_request = Write the title and description

# Context: Git panel: written text took the place of what the person had typed. Followed by an Undo button.
native-git_write_replaced = Replaced what you typed.

# Context: Git panel: the reply could not be used.
native-git_write_failed = The text couldn’t be read. Try again.

# Context: Git panel: no text came in time.
native-git_write_timed_out = Writing took too long. Try again.

# Context: Git panel, number of changed files. $count (number).
native-git_changes_plural =
    { $count ->
        [one] 1 change
       *[other] { $count } changes
    }

# Context: Git panel, how many of the changed files are staged. $count (string).
native-git_staged = { $count } staged

# Context: Git panel, button that commits the staged files. $count (number).
native-git_commit_files_plural =
    { $count ->
        [one] Commit 1 file
       *[other] Commit { $count } files
    }

# Context: Create pull request, the base branch field while it is empty.
native-git_default_branch = Default branch

# Context: Create pull request, the button that opens it.
native-git_create = Create

# Context: Create pull request, link that shows a field for another base repository.
native-git_other_repository = Other repository…

# Context: Diff tab, title when a branch has no changes. $base (string): branch it is compared with.
native-diff_nothing_new = Nothing new compared with { $base }

# Context: Diff tab, title when the branch itself is the base and has no changes. $base (string).
native-diff_nothing_new_on = Nothing new on { $base }

# Context: Diff tab, line under the title when there are no changes.
native-diff_nothing_new_hint = Edits and commits show up here.

# Context: Diff tab, title when the working tree is clean.
native-diff_all_committed = Everything is committed

# Context: Diff tab, title when the latest turn changed no files.
native-diff_nothing_this_turn = No changes this turn

# Context: Diff tab, button under an empty view.
native-diff_show_branch = Show branch changes

# Context: Settings, General: heading for the short text Zuse writes itself.
native-writing = Writing

# Context: Settings, General: the model that writes short text.
native-writing_model = Writing model

# Context: Settings, General: under "Writing model".
native-writing_model_description = Names threads and writes commit messages and pull requests. By default, each thread’s own agent does it with a small model.

# Context: Settings, General: the person's own instructions for written commit messages and pull requests.
native-git_instructions = Commit and pull request instructions

# Context: Settings, General: under "Commit and pull request instructions".
native-git_instructions_description = Followed whenever Zuse writes a commit message or pull request on this computer.

# Context: Settings, General: example instructions in the empty field.
native-git_instructions_placeholder = For example: use Conventional Commits and keep descriptions short.

native-refresh_saved_naming_choice = Refresh saved naming choice

native-use_this_folder = Use this folder

native-use_the_default_worktree_location = Use the default worktree location

native-choose_worktree_folder = Choose worktree folder

native-custom_worktree_location = Custom worktree location

native-retry_loading_accounts = Retry loading accounts

native-delete_cloud_chat = Delete Cloud chat?

native-copy_install_command = Copy install command

native-retry_updates = Retry updates

native-hosted_plugins = Hosted plugins

native-send_messages_with = Send messages with

native-compact_mode = Compact mode

native-compact_model_picker = Compact model picker

native-stop_agent_with_escape = Stop agent with Escape

native-stop_active_agent_with_escape = Stop active agent with Escape

native-direct_steer = Direct steer

native-direct_steer_description = Enter sends to a running agent right away. Alt+Enter always queues.

native-steer_message = Steer message

native-press_esc_again_to_clear = Press Esc again to clear

native-draft_stashed = Draft stashed

native-stashed_drafts = Stashed drafts

native-nothing_stashed = Nothing stashed yet

native-search_sent_messages = Search sent messages…

native-sent_messages = Sent messages

native-no_matching_messages = No matching messages

native-nothing_to_search = No sent messages yet

native-remove_attachments_before_stashing = Remove attachments before stashing this draft.

native-emoji = Emoji

native-open_pull_requests_in = Open pull requests in

native-move_chats_and_settings_from_electron = Move chats and settings from Electron

native-import_from_electron = Import from Electron

native-import_from_electron_f24edf6b = Import from Electron…

native-workspace_sync = Workspace sync

native-delete_action = Delete action

native-drop_sessions_here = Drop sessions here

native-switching = Switching…

native-new_side_chat = New side chat

native-add_action = Add action


native-open_voice = Open voice

native-end_voice = End voice

native-create_private_github_repository = Create private GitHub repository

native-clone_from_url = Clone from URL

native-load_more_repositories = Load more repositories

native-cloud_workspace_details = Cloud workspace details

native-pause_workspace = Pause workspace

native-copy_local_sync_folder = Copy local sync folder

native-retry_sync = Retry sync

native-view_options = View options

native-create_section = Create Section

native-clear_project_filter = Clear project filter

native-filter_by_project = Filter by project

native-loading_locations = Loading locations…

native-cleaning_up_local_files = Cleaning up local files…

native-open_a_project = Open a project

native-open_folder = Open folder

native-open_terminal = Open terminal

native-loading_files = Loading files…

native-open_visual = Open visual

native-reopen_visual = Reopen visual

native-opening_visual = Opening visual…

native-interactive_group = Interactive group

native-visual_tabs = Visual tabs

native-unsupported_visual_element = Unsupported visual element

native-preparing_canvas = Preparing canvas…

native-interactive_canvas = Interactive canvas

native-end_call = End call

native-resize_sidebar = Resize sidebar

native-managed_by_this_computer = Managed by this computer

native-browse_folders = Browse folders

native-use_default = Use default

native-loading_folders = Loading folders…

native-no_subfolders = No subfolders

native-enlarge_image = Enlarge image

native-preparing_preview = Preparing preview…

native-could_not_render_this_preview = Could not render this preview.

native-load_preview = Load preview

native-image_preview = Image preview

native-review_interrupted_tools = Review interrupted tools

native-copy_full_input = Copy full input

native-authorize_retry_after_inspection = Authorize retry after inspection

native-save_inspected_outcome = Save inspected outcome

native-copy_page = Copy page

native-loading_tool_details = Loading tool details…

native-retry_read = Retry read

native-continue_in_browser = Continue in browser

native-built_in = Built in

native-agent_actions = Agent actions

native-open_in_workspace = Open in workspace

native-web_preview = Web preview

native-loading_page = Loading page…

native-delete_permanently = Delete permanently

native-saved_chats = Saved chats

native-no_threads_in_this_project = No threads in this project

native-context_window_usage = Context window usage

native-context = Context

native-window_used = Window used

native-preparing = Preparing…

native-retry_source_selection = Retry source selection

native-clear_selected_source = Clear selected source

native-retry_source_list = Retry source list

native-enable_plugin = Enable plugin

native-back_to_settings = Back to settings

native-completion_sound_preset = Completion sound preset

native-completion_sound_presets = Completion sound presets

native-return_to_controller = Return to controller

native-forget_paired_access = Forget paired access

native-waiting = Waiting…

native-copy_url = Copy URL

native-local_stdio = Local (stdio)

native-dismiss_archive_error = Dismiss archive error

native-reduce_motion = Reduce motion

native-motion = Motion

native-pause_animations_in_background = Pause animations in background

native-provider_usage = Provider usage

native-no_provider_accounts_yet = No provider accounts yet

native-project_actions = Project actions

native-icon = Icon

# Git worktree setup hook; a command executed when a new worktree is created.
native-run_on_worktree_creation = Run on worktree creation

native-runs_on_new_worktrees = Runs on new worktrees

native-available_in_project_files = Available in project files

native-review_and_import = Review and import

native-loading_project_actions = Loading project actions…

native-account_actions = Account actions

native-restore_draft = Restore draft

native-provider_update_policy = Provider update policy

native-open_on_github = Open on GitHub

native-no_checks_reported = No checks reported.

native-no_pull_requests_in_this_view = No pull requests in this view.

native-check_host = Check host

native-checked = Checked

native-install_agent = Install agent

native-local_synced = Local (synced)

native-title_model = Title model

native-follow_thread_agent = Follow thread agent

native-latest_turn = Latest turn

native-history = History

native-checking_changes = Checking changes…

native-agent_provider_updates = Agent provider updates

native-review = Review

native-new_messages_join_the_queue = New messages join the queue

native-attach_images_or_files = Attach images or files

native-plugins_connections = Plugins & connections

native-sessions = Sessions

native-folder_on_connected_host = Folder on connected host

native-use_folder = Use folder

native-delete_image = Delete image

native-view_boxd_build_logs = View boxd build logs

native-no_image_builds_yet = No image builds yet.

native-runtime = Runtime

native-your_account_plugins_are_available_when_you_sign_in_with_the_same_zuse_account = Your account plugins are available when you sign in with the same { -brand-name } account.

native-electron_only_preferences_were_preserved_with_the_backup_they_have_not_been_appl_1276c192 = Electron-only preferences were preserved with the backup. They have not been applied as GPUI settings.

native-local_plugin_definitions_are_backed_up_command_based_electron_plugins_are_not_ye_76dff728 = Local plugin definitions are backed up. Command-based Electron plugins are not yet supported in GPUI.

native-you_can_retry_an_interrupted_import_without_duplicating_chats = You can retry an interrupted import without duplicating chats.

native-looking_for_electron_data = Looking for Electron data…

native-no_electron_profile_was_detected_on_this_computer = No Electron profile was detected on this computer.

native-local_plugin_definitions_will_be_backed_up_command_based_electron_plugins_are_no_37441bc7 = Local plugin definitions will be backed up. Command-based Electron plugins are not yet supported in GPUI.

native-imported_settings_replace_matching_gpui_preferences_other_gpui_preferences_stay_3e190ea2 = Imported settings replace matching GPUI preferences. Other GPUI preferences stay as they are.

native-no_matching_participants_you_can_type_any_username = No matching participants. You can type any @username.

native-inspect_the_tool_and_its_effects_before_authorizing_a_retry_saving_a_review_does_e9dcec1f = Inspect the tool and its effects before authorizing a retry. Saving a review does not run anything.

native-no_uncertain_tool_outcomes_remain = No uncertain tool outcomes remain.

native-let_agents_inspect_and_interact_with_the_device_in_this_chat = Let agents inspect and interact with the device in this chat.

native-checking_simulator_tools_on_the_chat_s_host = Checking simulator tools on the chat's host…

native-your_app_right_beside_your_chat = Your app, right beside your chat

native-run_an_ios_simulator_or_android_emulator_on_this_chat_s_host = Run an iOS Simulator or Android emulator on this chat’s host.

native-no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh = No devices found. Create a simulator in Xcode or an AVD in Android Studio, then refresh.

native-inline_review_threads_are_unavailable_refresh_or_open_this_pull_request_on_githu_857cf31e = Inline review threads are unavailable. Refresh or open this pull request on GitHub to read them.

native-localhost_opens_on_this_device_open_a_detected_preview_from_a_new_tab_to_reach_y_6c40a9dc = Localhost opens on this device. Open a detected preview from a new tab to reach your other device.

native-no_saved_permissions_yet_choose_always_allow_on_an_approval_prompt_to_save_one = No saved permissions yet. Choose Always allow on an approval prompt to save one.

native-only_allow_once_is_available_for_this_request = Only Allow once is available for this request.

native-large_file_preview_is_truncated_and_read_only = Large file preview is truncated and read-only.

native-zuse_finds_light_and_dark_variants_automatically = { -brand-name } finds light and dark variants automatically.

native-themes_colors_fonts_and_motion_for_this_app = Themes, colors, fonts and motion for this app.

native-follow_your_system_or_pin_a_light_or_dark_scheme = Follow your system, or pin a light or dark scheme.

native-capture_an_app_window_and_attach_it_to_a_chat = Capture an app window and attach it to a chat.

native-choose_how_new_chats_start = Choose how new chats start.

native-use_this_computer_from_your_phone_a_browser_or_another_computer = Use this computer from your phone, a browser, or another computer.

native-how_the_file_editor_saves_wraps_and_lists_files = How the file editor saves, wraps and lists files.

native-choose_when_zuse_alerts_you_about_agent_activity = Choose when { -brand-name } alerts you about agent activity.

native-start_relay_once_to_save_its_configuration = Start relay once to save its configuration.

native-leave_both_fields_blank_to_resume_the_saved_relay = Leave both fields blank to resume the saved relay.

native-private_token_file_on_this_computer = Private token file on this computer.

native-name_threads_with_the_session_agent = Name threads with the session agent

native-retry_thread_naming_settings = Retry thread naming settings

native-workspace_defaults_and_your_personal_app_preferences = Workspace defaults and your personal app preferences.

native-check_for_a_newer_version_of_zuse = Check for a newer version of { -brand-name }.

# Context: application-owned interface text; do not translate paths or product names.
native-updates_itself_from_package_manager = Installed with { $manager }. { -brand-name } updates itself, and brew upgrade works too.

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager = Installed with { $manager }. To update, run: { $command }

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager_steps = You installed { -brand-name } with { $manager }. Run { $command } in a terminal to update. A new version can take a few days to get there.

# Context: application-owned interface text; do not translate paths or product names.
native-copy_update_command = Copy command

native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on = Verify what's installed, signed in, and which subscription each provider runs on.

native-only_workspace_administrators_can_manage_these_connections = Only workspace administrators can manage these connections.

native-connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat = Connect tools from the catalog so agents can use them in any chat.

native-applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace = Applies when a chat first uses plugins. Existing plugin sessions keep their workspace.

native-plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat = Plugins give agents access to the tools you already use, in any chat.

native-this_workspace_is_on_another_computer = This workspace is on another computer

native-group_sessions_however_you_like = Group sessions however you like

native-choose_a_known_repository_or_enter_a_path_on_the_engine_host = Choose a known repository, or enter a path on the engine host.

native-partial_file_preview_editing_is_disabled = Partial file preview · Editing is disabled

native-choose_where_new_worktrees_are_created_on_this_computer_existing_threads_keep_th_3906f74d = Choose where new worktrees are created on this computer. Existing threads keep their current folders.

native-local_storage_for_new_agent_worktrees = Local storage for new agent worktrees.

native-reconnect_to_read_or_change_this_computer_s_worktree_location = Reconnect to read or change this computer’s worktree location.

native-this_folder_has_more_entries_enter_a_specific_path_to_open_it = This folder has more entries. Enter a specific path to open it.

native-remove_this_thread_from_the_workspace_this_cannot_be_undone_here_project_files_are_kept = Remove this thread from the workspace? This cannot be undone here. Project files are kept.

native-reconnect_to_manage_this_thread = Reconnect to manage this thread.

native-this_thread_is_no_longer_in_the_workspace = This thread is no longer in the workspace.

native-saved_variables_will_be_cleared = Saved variables will be cleared.

native-detailed_output_is_unavailable_for_this_result = Detailed output is unavailable for this result.

native-embedded_pages_are_unavailable_in_this_browser_open_the_url_in_a_new_tab = Embedded pages are unavailable in this browser. Open the URL in a new tab.

native-open_a_running_project_preview_above_or_enter_a_website_address = Open a running project preview above, or enter a website address.

native-project_proxy_urls_are_local_to_the_execution_computer_use_a_published_url_from_f4d971d6 = Project proxy URLs are local to the execution computer. Use a published URL from this browser.

native-this_permanently_removes_all_conversations_cloud_files_and_recovery_backups_for_cb2de551 = This permanently removes all conversations, Cloud files and recovery backups for this chat. This cannot be undone.

native-push_this_branch_first_blank_base_and_repository_use_hosted_defaults = Push this branch first. Blank base and repository use hosted defaults.

native-partial_status_actions_are_unavailable = Partial status. Actions are unavailable.

native-save_local_edits_before_returning_to_your_controller = Save local edits before returning to your controller.

native-this_reloads_the_tab_save_local_drafts_first = This reloads the tab. Save local drafts first.

native-choose_how_the_app_animates = Choose how the app animates.

native-follow_system_motion_preferences_keep_animations_still_or_allow_motion = Follow system motion preferences, keep animations still, or allow motion.

native-keep_animations_still_while_the_app_is_out_of_focus = Keep animations still while the app is out of focus.

native-usage_and_plan_information_reported_by_your_signed_in_agents = Usage and plan information reported by your signed-in agents.

native-sign_in_to_an_agent_to_see_its_plan_and_usage_here = Sign in to an agent to see its plan and usage here.

native-save_commands_for_this_project_and_run_them_in_the_selected_thread_s_checkout = Save commands for this project and run them in the selected thread’s checkout.

native-open_a_thread_in_a_project_to_manage_its_actions = Open a thread in a project to manage its actions.

native-commands_run_only_when_you_choose_run_or_when_enabled_for_new_worktrees = Commands run only when you choose Run, or when enabled for new worktrees.

native-run_this_setup_command_when_a_new_worktree_is_created = Run this setup command when a new worktree is created.

native-no_saved_actions_yet_add_a_command_or_import_one_below = No saved actions yet. Add a command or import one below.

native-read_only_preview_restore_this_chat_to_continue_working = Read-only preview. Restore this chat to continue working.

native-usage_not_reported_for_this_account = Usage not reported for this account.

native-recovered_drafts_review_chat_and_queue_before_restoring = Recovered drafts · Review chat and queue before restoring

native-choose_which_agent_and_model_automatically_name_new_threads_on_this_computer = Choose which agent and model automatically name new threads on this computer.

native-follow_the_thread_s_agent_or_choose_a_specific_model_this_does_not_change_your_chat_model = Follow the thread’s agent, or choose a specific model. This does not change your chat model.

native-partial_snapshot_refresh_to_check_for_more_changes = Partial snapshot — refresh to check for more changes.

native-this_removes_the_saved_cloud_image_and_stops_its_storage_charges_existing_worksp_8658360a = This removes the saved cloud image and stops its storage charges. Existing workspaces, conversations and files are preserved. Build another image before starting new workspaces.

native-undo = Undo

native-redo = Redo

native-cut = Cut

native-paste = Paste

native-select_all = Select All

native-hide_zuse = Hide { -brand-name }

native-hide_others = Hide Others

native-show_all = Show All

native-quit_zuse = Quit { -brand-name }

native-minimize = Minimize

native-zoom = Zoom

native-close_window = Close Window

native-appearance_system = Appearance: System

native-appearance_light = Appearance: Light

native-appearance_dark = Appearance: Dark

native-services = Services

native-loading_diff = Loading diff

native-merging = Merging

native-requirements = REQUIREMENTS

native-load_more = Load more…

native-discard_changes = Discard Changes

native-check_for_updates = Check for updates

native-usage_appears_after_the_first_response = Usage appears after the first response.

native-agent_access = AGENT ACCESS

native-delete_saved_image = Delete saved image?

native-previous_builds = Previous builds

native-light = Light

native-dark = Dark

native-keyboard_shortcuts_for_the_browser_workspace = Keyboard shortcuts for the browser workspace.

native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e = Verify what’s installed, signed in, and which subscription each provider runs on.

native-your_zuse_account_and_the_tools_shared_across_your_agents = Your { -brand-name } account and the tools shared across your agents.

native-provider_accounts_plans_and_current_usage = Provider accounts, plans and current usage.

native-read_saved_conversations_or_restore_them_to_your_workspace = Read saved conversations or restore them to your workspace.

native-cloud_workspaces_beta = Cloud workspaces (Beta)

native-no_other_computers_yet = No other computers yet

native-cloud_workspaces = Cloud workspaces

native-accounts_usage = Accounts & usage

native-connect_github_and_your_coding_agents_then_keep_work_running_when_this_app_is_closed = Connect GitHub and your coding agents, then keep work running when this app is closed.

# Product name remains unchanged in every language.
-brand-name = Zuse

# Label, accessibility name and preview notice belong to the language control.
native-language_settings = { common-language }
    .aria-label = { common-language }
    .description = { common-draftNotice }

# Context: application-owned interface text.
native-partial_changes = Partial snapshot — some changes could not be loaded.

# Context: application-owned interface text.
native-copy_checkout = Copy checkout command

# Context: application-owned interface text.
native-base_conflicts = GitHub reports conflicts with the base branch.

# Context: application-owned interface text.
native-forked_from = Forked from

# Context: application-owned interface text.
native-up = Up

# Context: application-owned interface text.
native-drop_to_mention = Drop to mention

# Context: application-owned interface text.
native-in_home = In Home

# Context: application-owned interface text.
native-current = CURRENT

# Context: application-owned interface text.
native-agent_options = Agent options

# Context: new-chat landing screen and local account status.
native-what_build_today = What should we build today?

# Context: new-chat landing screen and local account status.
native-what_build_in = What should we build in { $name }?

# Context: new-chat landing screen and local account status.
native-start_conversation_shortcut = Start a conversation with Cmd/Ctrl N

# Context: new-chat landing screen and local account status.
native-archived_threads = Archived threads

# Context: new-chat landing screen and local account status.
native-no_matching_threads = No matching threads

# Context: new-chat landing screen and local account status.
native-try_title_project_branch = Try a title, project, or branch

# Context: new-chat landing screen and local account status.
native-composer_placeholder = Do anything…

# Context: new-chat landing screen and local account status.
native-agent_default = Agent default

# Context: new-chat landing screen and local account status.
native-reconnecting = Reconnecting to your engine…

# Context: new-chat landing screen and local account status.
native-loading_account = Loading account…

# Context: new-chat landing screen and local account status.
native-account_unavailable = Account unavailable

# Context: new-chat landing screen and local account status.
native-reconnect_account = Reconnect this computer to load the saved account session.

# Context: new-chat landing screen and local account status.
native-local_workspace = Local workspace

# Context: new-chat landing screen and local account status.
native-no_messages_archived = No messages in this archived chat.

# Labels for conversation and composer keyboard commands.
native-shortcut_previous_message = Previous sent message
native-shortcut_next_message = Next sent message
native-shortcut_queue_message = Queue message
native-shortcut_delete_line_start = Delete to line start
native-shortcut_delete_line_end = Delete to line end
native-shortcut_delete_word = Delete previous word
native-shortcut_stop_agent = Stop agent (press twice)
native-shortcut_show_shortcuts = Keyboard shortcuts
native-shortcut_sensitive_text = Show or hide sensitive text
native-shortcut_find_in_chat = Find in chat
native-shortcut_model_picker = Open model picker
native-shortcut_reasoning = Cycle reasoning effort
native-shortcut_fast_mode = Toggle fast mode
native-shortcut_tool_details = Expand/collapse tool details
native-shortcut_task_list = Toggle task list
native-shortcut_stop_background = Stop background tasks
native-shortcut_yank = Paste deleted text
native-shortcut_yank_pop = Cycle deleted text
native-shortcut_stash = Stash draft
native-shortcut_history = Search sent messages

# Context: composer add menu and plan mode toggle.
native-composer_add_to_message = Add to message

# Context: composer add menu and plan mode toggle.
native-composer_attach_images = Attach images

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_description = Inspects and proposes without changing files.

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_unavailable = Not available for this agent

# Context: composer add menu and plan mode toggle.
native-composer_plan_chip = Plan

# Context: composer add menu and plan mode toggle.
native-composer_cloud_plan_unavailable = Plan mode is unavailable for cloud launches. Turn it off before starting.

# Context: pull request watch switch that lets the chat fix failing checks, review comments and merge conflicts.
native-pr_watch_auto_fix = Auto-fix CI and reviews

# Context: the same switch once all repairs are used; turning it on grants a fresh budget.
native-pr_watch_restart_auto_fix = Restart auto-fix

# Context: CI repairs already made out of the allowed number, beside the auto-fix switch.
# $used (number): repairs made. $limit (number): repairs allowed.
native-pr_watch_repairs_used = { $used } of { $limit } used

# Context: tooltip for the auto-fix switch.
native-pr_watch_auto_fix_help = Let this chat fix failing CI, review comments and merge conflicts, up to five times per PR, committing and pushing normally. It never force-pushes, merges or replies on the PR. On by default for PRs this chat opens. Restarting grants a fresh budget after you review earlier follow-ups.

# Context: Settings > General, release channel explanation. Track changes do not downgrade local data.
native-release_channel_description = Stable receives tested releases. Preview receives early builds. Switching channels waits for a newer version; your sessions stay in place.

# Context: "What's new" card and dialog heading. Keep the product name. $version (string): release version, e.g. 0.26.1.
native-whats_new_title = Zuse { $version }

# Context: "What's new" dialog, counts of changes in the release by kind. $added, $changed, $fixed (number).
native-whats_new_summary = { $added } new · { $changed } improved · { $fixed } fixed

# Context: "What's new" dialog primary button; closes it and hides the sidebar card for this version.
native-whats_new_got_it = Got it

# Context: "What's new" dialog footer link to the website changelog with every release.
native-whats_new_all_releases = All releases

# Context: "What's new" dialog footer button; opens this release's full notes on the website changelog.
native-whats_new_full_release = Full release notes

# Context: "What's new" dialog footer, shows the next newer release.
native-whats_new_next = Next

# Context: "What's new" dialog footer, accessible label for the button showing the previous (older) release.
native-whats_new_previous = Previous

# Context: "What's new" dialog, link to the rest of a release's notes. $count (number): changes not listed.
native-whats_new_more_plural =
    { $count ->
        [one] 1 more change
       *[other] { $count } more changes
    }

# Context: tooltip on the close button of the sidebar "What's new" card.
native-whats_new_dismiss = Dismiss

# Context: accessible label of the sidebar "What's new" card. $version (string): release version.
native-whats_new_open = Open what's new in Zuse { $version }

# Context: app menu item under "Check for Updates", opens the release notes dialog for this version.
native-whats_new_menu = What's New





# Context: composer tray, Background work row: running subagents. $count (number).
native-background_work_agents_plural =
    { $count ->
        [one] 1 agent
       *[other] { $count } agents
    }

# Context: composer tray, Background work row: running background processes. $count (number).
native-background_work_tasks_plural =
    { $count ->
        [one] 1 task
       *[other] { $count } tasks
    }

# Context: composer tray, accessible label of the Background work row while collapsed.
native-background_work_expand = Show background work

# Context: composer tray, accessible label of the Background work row while expanded.
native-background_work_collapse = Hide background work

# Context: composer tray, accessible label of a running subagent row; opens its transcript.
native-background_work_open_agent = Open agent

# Context: composer, caption under an attached context card's title (for example a pull request under review).
native-context_for_message = Context for this message

# Context: Settings, Storage: line under the page title.
native-storage_description = See what Zuse keeps on this computer and remove what you don't need.

# Context: Settings, Storage: heading over what Zuse keeps on disk. $size (string): total, e.g. 9.2 GB.
native-storage_used = Zuse uses { $size }

# Context: Settings, Storage: under the heading. $size (string): free space on the disk.
native-storage_free = { $size } free on this disk

# Context: Settings, Storage: under the Worktrees row.
native-storage_worktrees_detail = Folders of chats that aren't archived

# Context: Settings, Storage: row for files saved from archived chats.
native-storage_archives = Archived files

# Context: Settings, Storage: under that row.
native-storage_archives_detail = Files outside Git, saved from archived chats

# Context: Settings, Storage: row for the saved starting point of each chat's latest turn.
native-storage_turns = Latest changes

# Context: Settings, Storage: under that row.
native-storage_turns_detail = Where each chat's latest turn started, for the Changes view

# Context: Settings, Storage: row for the conversations themselves.
native-storage_chats = Chats

# Context: Settings, Storage: under that row.
native-storage_chats_detail = Messages and chat history

# Context: Settings, Storage: heading of the automatic cleanup card.
native-storage_cleanup = Automatic cleanup

# Context: Settings, Storage: label of the age menu.
native-storage_limit = Remove large files from archived chats

# Context: Settings, Storage: under the age menu's label.
native-storage_limit_detail = The chat, its code and small files stay. Repository copies and databases are only removed by you.

# Context: Settings, Storage: age menu, off.
native-storage_never = Never

# Context: Settings, Storage: age menu. $count (number): days after the chat was archived.
native-storage_days_plural =
    { $count ->
        [one] After 1 day
       *[other] After { $count } days
    }

# Context: Settings, Storage: heading over the list of archives with large files.
native-storage_large = Large files in archived chats

# Context: Settings, Storage: under that heading.
native-storage_large_detail = These come back when you restore the chat, unless you remove them.

# Context: Settings, Storage: shown instead of the list.
native-storage_empty = No large files in archived chats.

# Context: Settings, Storage: title of an archive whose chat is not known.
native-storage_unknown = Unknown chat

# Context: Settings, Storage: button removing every listed large file.
native-storage_remove_all = Remove all

# Context: Settings, Storage: button removing one file, or an archive's files.
native-storage_remove = Remove

# Context: Settings, Storage: button showing more archives.
native-storage_show_more = Show more

# Context: Settings, Storage: dialog title. $size (string): what will be freed.
native-storage_confirm = Remove { $size } of files?

# Context: Settings, Storage: dialog text.
native-storage_confirm_body = They can't be recovered. The chat, its code and small files stay.

# Context: Settings, Storage: dialog warning for repository copies and databases.
native-storage_confirm_work = This may hold work that isn't saved anywhere else.

# Context: Settings, Storage: dialog title when choosing an age limit.
native-storage_confirm_limit = Remove large files automatically?

# Context: Settings, Storage: dialog text. $size (string): what is removed right away.
native-storage_confirm_limit_now = { $size } will be removed now, and more as archives reach this age. Removed files can't be recovered. The chat, its code and small files stay.

# Context: menu of Zuse's icon in the macOS menu bar or the Windows or Linux tray.
# Heading over the chats and Interns waiting for the user's answer or approval.
native-tray_needs_you = Needs you

# Context: tray menu, heading over the chats whose agent is running.
native-tray_working = Working

# Context: tray menu, heading over the chats used last.
native-tray_recent = Recent

# Context: tray menu, last row under a heading, opens Zuse. $count (number): chats left out.
native-tray_more_plural =
    { $count ->
        [one] 1 more…
       *[other] { $count } more…
    }

# Context: tray menu, a chat that has no title yet.
native-tray_untitled_chat = Untitled chat

# Context: tray menu, captures the window in front and adds it to a chat.
native-tray_capture_appshot = Capture Appshot…

# Context: tray menu while Appshots are turned off, opens their settings.
native-tray_set_up_appshots = Set Up Appshots…

# Context: tray menu, shows Zuse's window.
native-tray_open_zuse = Open { -brand-name }

# Context: notification shown once, when the last window closes and Zuse stays in the tray.
native-tray_still_running = { -brand-name } is still running

# Context: text of the same notification.
native-tray_still_running_body = Your agents keep working. Open or quit { -brand-name } from its icon in the tray.

# Context: Settings, Storage: kind of file, an application.
native-storage_app = App

# Context: Settings, Storage: kind of file.
native-storage_installer = Installer

# Context: Settings, Storage: kind of file.
native-storage_test_results = Test results

# Context: Settings, Storage: kind of file, a code library bundle.
native-storage_framework = Framework

# Context: Settings, Storage: kind of file, such as a zip.
native-storage_compressed = Compressed file

# Context: Settings, Storage: kind of folder, a Git repository.
native-storage_repository = Repository copy

# Context: Settings, Storage: kind of file.
native-storage_database = Database

# Context: Settings, Storage: kind of file, anything else.
native-storage_file = File

# Context: Settings, Storage: while sizes are read.
native-storage_measuring = Measuring…

# Context: Settings, Storage: the selected computer runs an older version.
native-storage_outdated = Update Zuse on this computer to see its storage.

# Context: Settings, General: switch that covers sensitive text on screen.
native-hide_sensitive_text = Hide sensitive text

# Context: Settings, General: under that switch.
native-hide_sensitive_text_detail = Cover keys, passwords, email and IP addresses, and amounts of money while you share or record your screen. Copying and sending still use the real text.

# Context: tooltip of the button in the window's corner while that switch is on. It turns the switch off.
native-show_sensitive_text = Show sensitive text

# Context: in the middle of a window that is covered as a whole while that switch is on, above the button that turns the switch off.
native-window_covered = This window is covered while sensitive text is hidden.

# Context: Settings, General: heading of the setting about long chats.
native-compact_idle_group = Long chats

# Context: Settings, General: when a long Claude chat that sits idle is replaced by a summary (compacted).
native-compact_idle = Compact long Claude chats

# Context: Settings, General: under "Compact long Claude chats". The plan is the person's subscription with the provider.
native-compact_idle_detail = After a break, Claude has to read a long chat again, which is slow and uses more of your plan. Compacting replaces it with a summary, which uses some of your plan too.

# Context: Choice of "Compact long Claude chats": offered when the person comes back to the chat.
native-compact_idle_on_return = When I return

# Context: Choice of "Compact long Claude chats": done without asking, before the provider drops its copy of the chat (the cache).
native-compact_idle_before_expiry = Before the cache expires

# Context: Choice of "Compact long Claude chats".
native-compact_idle_never = Never

# Context: Settings, General: what "When I return" does.
native-compact_idle_on_return_detail = A Compact button appears in the message box once Claude no longer has the chat cached.

# Context: Settings, General: what "Before the cache expires" does.
native-compact_idle_before_expiry_detail = Zuse compacts an idle chat shortly before the cache expires. That is about an hour after its last turn on a subscription, and five minutes with an API key.

# Context: Button in the message box, beside the context ring: replaces the long chat by a summary for the agent.
native-compact_offer = Compact

# Context: Asks before a long chat is replaced by a summary, in the card of the Compact button.
native-compact_confirm = Compact this chat?

# Context: What compacting does, under "Compact this chat?".
native-compact_confirm_detail = Claude no longer has it cached, so your next message would read all of it again. Compacting keeps a summary instead, and uses some of your plan. Your messages stay here.

# Context: Settings, General: heading of the keep awake setting, about the computer going to sleep.
native-keep_awake_group = Sleep

# Context: Settings, General: when chats at work keep the computer from sleeping.
native-keep_awake = Keep this computer awake

# Context: Settings, General: under "Keep this computer awake".
native-keep_awake_detail = Stops it from sleeping while a chat works. The screen can still turn off. Closing the lid or choosing Sleep still puts it to sleep.

# Context: Choice of "Keep this computer awake": not on battery.
native-keep_awake_plugged_in = While plugged in

# Context: Choice of "Keep this computer awake": also on battery.
native-keep_awake_always = Always

# Context: Choice of "Keep this computer awake".
native-keep_awake_never = Never

# Context: Settings and the card of the cup in the sidebar: the computer does not sleep because of this chat. $chat (string): its title.
native-keep_awake_for_chat = Kept awake for "{ $chat }"

# Context: Settings and the card of the cup in the sidebar: the computer does not sleep because of these chats. $count (number): chats at work.
native-keep_awake_for_chats_plural =
    { $count ->
        [one] Kept awake for 1 chat
       *[other] Kept awake for { $count } chats
    }

# Context: Settings and the card of the cup in the sidebar: the computer does not sleep because of a chat in a Zuse workspace that is not on screen.
native-keep_awake_elsewhere = Kept awake for a chat in another workspace

# Context: Settings: under "Keep this computer awake" when it is set to "While plugged in".
native-keep_awake_on_battery = A chat is working, but this computer is on battery and may sleep.

# Context: Settings: under "Keep this computer awake" on a Linux server.
native-keep_awake_no_login_session = Not available here. Linux offers it only in a login session, and Zuse runs without one.

# Context: Settings: under "Keep this computer awake".
native-keep_awake_unsupported = Not available here. This computer's system doesn't offer it.

# Context: Tooltip of the cup in the sidebar and title of its card: Zuse stops this computer from sleeping while chats work.
native-keep_awake_this_computer = Keeping this computer awake

# Context: Tooltip of the cup in the sidebar and title of its card: the same for another computer. $computer (string): its name.
native-keep_awake_computer = Keeping { $computer } awake

# Context: Tooltip of the cup in the sidebar: the same for several computers. $count (number): how many.
native-keep_awake_computers_plural =
    { $count ->
        [one] Keeping 1 computer awake
       *[other] Keeping { $count } computers awake
    }

# Context: Card of the cup in the sidebar: a switch. On keeps the computer awake while chats work, off never does.
native-keep_awake_when = Keep awake

# Context: Card of the cup in the sidebar: what "Keep awake" does, behind a small info icon beside it. It is about the computer the card shows.
native-keep_awake_when_detail = Won't sleep while a chat works. Closing the lid still puts it to sleep.

# Context: Card of the cup in the sidebar: a switch under "Keep awake". On keeps the computer awake on battery too, off only while it is plugged in.
native-keep_awake_also_on_battery = Also on battery

# Context: Card of the cup in the sidebar: what "Also on battery" does, behind a small info icon beside it.
native-keep_awake_also_on_battery_detail = Stays awake unplugged too. Uses more battery.

# Context: Title of the card of the cup in the sidebar when this computer is no longer kept awake.
native-keep_awake_can_sleep = This computer can sleep now

# Context: The same for another computer. $computer (string): its name.
native-keep_awake_computer_can_sleep = { $computer } can sleep now

# Context: Approval card, a short button next to "Allow once": allow it for the whole chat.
native-permission_this_chat = This chat

# Context: Approval card, a short button next to "Allow once": allow it in the whole project from now on.
native-permission_always = Always

# Context: Approval card, tooltip of the picker; quotes the two buttons.
native-permission_scope_tip = What “This chat” and “Always” allow

# Context: Chat, an MCP server's view: button that agrees to what an MCP server's view asks.
native-mcp_app_allow = Allow

# Context: Chat, an MCP server's view: button that agrees, and to the same tool again while this view is open.
native-mcp_app_always = Always allow here

# Context: Chat, an MCP server's view: button that refuses what an MCP server's view asks.
native-mcp_app_deny = Don't allow

# Context: Chat, an MCP server's view: question above the tool's arguments. $tool is the tool's name, $server the MCP server's.
native-mcp_app_run_tool = Let this view run “{ $tool }” on { $server }?

# Context: Chat, an MCP server's view: question above a web address.
native-mcp_app_open_link = Open this link?

# Context: Chat, an MCP server's view: question above the message. $server is the MCP server's name.
native-mcp_app_send_message = Send this message from { $server } to the chat?

# Context: Chat, an MCP server's view: question above a file name.
native-mcp_app_save_file = Save this file?

# Context: Chat, an MCP server's view: button.
native-mcp_app_full_screen = Full screen

# Context: Chat, an MCP server's view: button.
native-mcp_app_exit_full_screen = Exit full screen

# Context: Chat, an MCP server's view: chip: the view can no longer reach its server.
native-mcp_app_ended = Not live

# Context: Chat, an MCP server's view: tooltip of the chip.
native-mcp_app_ended_detail = The agent's session has ended. This is the last result.

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_loading = Loading view…

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_waiting = Waiting for the connection…

# Context: Chat, an MCP server's view: in place of the view, when the tool had no plain result.
native-mcp_app_failed = This view couldn't be shown.

# Context: Chat, an MCP server's view: above the tool's plain result.
native-mcp_app_failed_result = This view couldn't be shown. Here is the tool's result.

# Context: Chat, an MCP server's view: button that loads the view again.
native-mcp_app_retry = Try again
# Context: Shown on an agent's question when its answer could not leave: the chat's computer is not connected. The answer is kept.
native-question_not_connected = Not connected, so your answer wasn’t sent.

# Context: Prompt links. Notice: an opened prompt link carries no text.
native-prompt_link_no_prompt = That link has no prompt in it.

# Context: Prompt links. Notice: an opened prompt link's text is over the limit.
native-prompt_link_too_long = That link’s prompt is over 8,000 characters.

# Context: Prompt links. Notice: every character of an opened prompt link was invisible.
native-prompt_link_only_hidden = That link’s prompt has no visible text.

# Context: Prompt links. Notice: an opened prompt link's repository isn't an address.
native-prompt_link_bad_repository = Zuse can’t read the repository in that link.

# Context: Prompt links. Notice: the new chat for a prompt link couldn't open.
native-prompt_link_no_chat = Couldn’t open a new chat for that link.

# Context: Prompt links. Button on a message you sent: copies a link that opens Zuse with this message written.
native-prompt_link_copy = Copy prompt link

# Context: Prompt links. Notice after copying a prompt link.
native-prompt_link_copied = Prompt link copied

# Context: Prompt links. Notice after copying a prompt link of a message that also has attachments.
native-prompt_link_copied_text = Prompt link copied without files and notes

# Context: Prompt links. Notice: the text can't be a prompt link.
native-prompt_link_copy_too_long = Over 8,000 characters, too long for a link.

# Context: Prompt links. Notice: nothing visible to put in a prompt link.
native-prompt_link_copy_empty = There is no text to put in a link.

# Context: Prompt links. Dialog title: a prompt from a link, shown before it becomes a draft.
native-prompt_link_review_title = Check this prompt first

# Context: Prompt links. Dialog text under "Check this prompt first".
native-prompt_link_review_body = It came from a link. Nothing is sent until you send it.

# Context: Prompt links. Dialog title: a prompt link opened while the new chat already has a draft.
native-prompt_link_draft_title = You have an unsent draft

# Context: Prompt links. Dialog text under "You have an unsent draft".
native-prompt_link_draft_body = Add the prompt from this link below it, or replace its text.

# Context: Prompt links. Dialog warning. $count (number): characters removed from the prompt.
native-prompt_link_hidden_plural =
    { $count ->
        [one] 1 invisible character was removed.
       *[other] { $count } invisible characters were removed.
    }

# Context: Prompt links. Dialog warning: the prompt has long web addresses.
native-prompt_link_addresses = The message box shortens web addresses. Here they are whole.

# Context: Prompt links. Dialog button: put the prompt below the draft.
native-prompt_link_add = Add to draft

# Context: Prompt links. Dialog button: put the prompt in place of the draft's text.
native-prompt_link_replace = Replace text

# Context: Prompt links. Dialog button: write the prompt into a new chat.
native-prompt_link_use = Use prompt

# Context: Prompt links. Notice. $name (text): the agent or model a prompt link asked for.
native-prompt_link_unavailable = { $name } unavailable, using the default

# Context: Settings, Voice: page subtitle.
native-dictation_about = Talk instead of typing.

# Context: Settings, Voice: label of the choice of who turns speech into text.
native-dictation_listener = Transcribe with

# Context: A choice under "Transcribe with": the speech recognition built into macOS.
native-dictation_system = Apple speech recognition

# Context: Under "Apple speech recognition".
native-dictation_system_note = Audio stays on this Mac.

# Context: A choice under "Transcribe with": Zuse's own speech model.
native-dictation_local = This computer

# Context: Under "This computer".
native-dictation_local_note = Fast, 14 languages. Audio stays on this computer.

# Context: A choice under "Transcribe with": a slower speech model that knows about 100 languages.
native-dictation_multilingual = This computer, more languages

# Context: Under "This computer, more languages".
native-dictation_multilingual_note = Slower, about 100 languages. Audio stays on this computer.

# Context: Under the choice "Codex".
native-dictation_codex_note = Sends audio to OpenAI with your Codex sign-in.

# Context: Settings, Voice: Codex was chosen but nobody is signed in to it on this computer.
native-dictation_codex_missing = Sign in to Codex under Agents to use it.

# Context: Settings, Voice: row about the downloaded speech model.
native-dictation_model = Speech model

# Context: Settings, Voice: how large the downloaded speech model is.
native-dictation_model_size = { $size } on this computer

# Context: Settings, Voice: the speech model has to be downloaded before dictating.
native-dictation_model_missing = Needed once. Works offline after that.

# Context: Card above the microphone before the first dictation.
native-dictation_setup_title = Dictate on this computer

# Context: Card above the microphone before the first dictation.
native-dictation_setup_body = Works offline after one download. What you say stays on this computer.

# Context: Button that downloads the speech model.
native-dictation_download = Download { $size }

# Context: Button that lets macOS download its own speech model.
native-dictation_download_system = Download

# Context: Button that opens the other ways to dictate in Settings.
native-dictation_other = Other options

# Context: While the speech model downloads.
native-dictation_downloading = Downloading the speech model

# Context: While macOS downloads its own speech model and gives no size.
native-dictation_downloading_note = This can take a few minutes.

# Context: How much of the speech model has arrived, such as "120 MB of 335 MB".
native-dictation_progress = { $received } of { $total }

# Context: The download arrived and its checksum is compared.
native-dictation_checking = Checking the download…

# Context: Heading of the card above the microphone once the speech model is there.
native-dictation_ready_title = Ready to dictate

# Context: The speech model is ready and the card above the microphone is still open.
native-dictation_ready = Press the microphone and talk.

# Context: The card above the microphone when the person had turned dictation off.
native-dictation_off = Dictation is off

# Context: Under "Dictation is off".
native-dictation_off_body = Turn it on to talk instead of typing.

# Context: Button that turns dictation on again.
native-dictation_turn_on = Turn on

# Context: Heading of the card above the microphone when the speech model could not be downloaded.
native-dictation_failed_title = The download didn't finish

# Context: The speech model download failed.
native-dictation_problem_connection = Check your connection and try again.

# Context: The speech model download failed.
native-dictation_problem_disk = There isn't enough space on this disk.

# Context: The speech model download failed its checksum.
native-dictation_problem_checksum = The file arrived damaged. Download it again.

# Context: The speech model download failed.
native-dictation_problem_other = The speech model couldn't be saved. Try again.

# Context: Heading of the card above the microphone on a computer that can't run the speech model.
native-dictation_none_title = Use Codex to dictate

# Context: Nothing on this computer can turn speech into text.
native-dictation_none = This computer can't run the speech model. Sign in to Codex under Agents instead.

# Context: Heading of the card above the microphone when this computer's Zuse is too old.
native-dictation_outdated_title = Zuse needs an update

# Context: The app is newer than the Zuse running on this computer.
native-dictation_outdated = Update Zuse on this computer to dictate without an account.

# Context: Settings, Voice: how the microphone in the message box works.
native-dictation_how = Press the microphone in the message box and talk. Press it again to add the text, or hold it while you talk.

# Context: Settings, Voice: below the name of the dictation shortcut.
native-dictation_shortcut = Press to start and stop, or hold while you talk.

# Context: Settings, Voice: title above the person's own list of words.
native-dictation_words = Your words

# Context: Settings, Voice: what the list of words is for.
native-dictation_words_about = Names and terms dictation should get right. Words that sound the same are corrected too.

# Context: Settings, Voice: placeholder for a new word. Tokio is a programming library; keep it.
native-dictation_word_write = Add a word, such as Tokio

# Context: Settings, Voice: placeholder for what dictation writes instead of the word.
native-dictation_word_heard = Heard as (optional)

# Context: Settings, Voice: label of the button that removes a word from the list.
native-dictation_word_remove = Remove { $word }

# Context: Stands in for the computer's name, in the middle of a sentence.
native-dictation_your_computer = your computer

# Context: Web, Settings, Voice: where dictated audio goes.
native-dictation_web_note = Audio goes only to { $computer }.

# Context: Web, Settings, Voice: under the choice named after the computer.
native-dictation_web_local_note = Fast, 14 languages. Audio goes only to { $computer }.

# Context: Web: a slower speech model on the named computer.
native-dictation_web_multilingual = { $computer }, more languages

# Context: Web, Settings, Voice: under the slower model.
native-dictation_web_multilingual_note = Slower, about 100 languages. Audio goes only to { $computer }.

# Context: Web, Settings, Voice: under the choice "Codex".
native-dictation_web_codex_note = { $computer } sends audio to OpenAI with its Codex sign-in.

# Context: Web: title of the card above the microphone before the first dictation.
native-dictation_web_setup_title = Dictate with { $computer }

# Context: Web: card above the microphone before the first dictation.
native-dictation_web_setup = Works offline after one download. Audio goes only to { $computer }.

# Context: Web: the speech model is ready and the card above the microphone is still open.
native-dictation_web_ready = Select the microphone and talk.

# Context: Web: the browser app is newer than the Zuse on the computer.
native-dictation_web_outdated = Update Zuse on { $computer } to dictate here.

# Context: Web: nothing on the computer can turn speech into text.
native-dictation_web_none = { $computer } can't run the speech model. You can dictate with Codex once it is signed in there.

# Context: Web, Settings, Voice: how large the downloaded speech model is.
native-dictation_web_model_size = { $size } on { $computer }

# Context: Web, Settings, Voice: how the microphone works.
native-dictation_web_how = Select the microphone in the message box and talk. Select it again to add the text to your message.

# Context: The microphone button at rest.
native-dictation_start = Dictate

# Context: Web: the browser opens the microphone.
native-dictation_web_opening = Opening the microphone…

# Context: The microphone button while listening.
native-dictation_stop = Stop and add the text

# Context: Web: the microphone button while the computer transcribes.
native-dictation_web_cancel = Transcribing. Select to cancel.

# Context: Web: the recording had no words.
native-dictation_web_no_speech = No speech heard.

# Context: Web: the person or browser refused the microphone.
native-dictation_web_denied = Allow the microphone for this site in your browser, then try again.

# Context: Web: the device has no microphone.
native-dictation_web_no_microphone = No microphone found.

# Context: Web: the microphone could not be opened.
native-dictation_web_microphone_failed = The microphone didn't open. Try again.

# Context: Web: the page was opened over plain HTTP.
native-dictation_web_insecure = Your browser only shares the microphone over HTTPS or on the computer itself.

# Context: Web: the transcription failed without a reason.
native-dictation_web_failed = Dictation didn't work. Your message is unchanged.

# Context: Settings switch: underline misspelled words in the message composer.
native-spelling_check = Check spelling

# Context: Settings: what the spelling switch does on desktop.
native-spelling_check_detail = Underline misspelled English words in your message. Right-click one for suggestions. Code, paths and commands are left alone.

# Context: Settings switch: fix typos while typing.
native-spelling_auto_correct = Auto-correct

# Context: Settings: what the auto-correct switch does on desktop.
native-spelling_auto_correct_detail = Fix common English typos when you finish a word. Undo brings back what you typed.

# Context: Settings: the person's own dictionary.
native-spelling_words = Words you added

# Context: Settings: what being in the person's own dictionary means.
native-spelling_words_detail = Never underlined or corrected.

# Context: Right-click menu of a misspelled word: accept it from now on.
native-spelling_add_word = Add to dictionary

# Context: Right-click menu of a misspelled word nothing is close to.
native-spelling_no_suggestions = No suggestions

# Context: Web settings: the browser itself checks the spelling.
native-spelling_check_web_detail = Let your browser underline misspelled words in your message.

# Context: Web settings: the browser or touch keyboard itself corrects.
native-spelling_auto_correct_web_detail = Let your browser or keyboard fix typos in your message.

# Context: Settings, before the dictionary is downloaded: what spelling does and that it needs a download, offered by the button beside it.
native-spelling_install_detail = Underline misspelled English words and fix typos in your messages. This needs a dictionary. Messages are checked on this computer.

# Context: Settings: the spelling dictionary is being downloaded.
native-spelling_downloading = Downloading the dictionary…

# Context: Settings: saving the downloaded spelling dictionary failed.
native-spelling_download_failed = The dictionary couldn't be saved. Try again.

# Context: Settings: the downloaded dictionary, with a button to remove it.
native-spelling_dictionary = English dictionary

# Context: Settings: the space the dictionary takes, such as 1 MB, and where checking happens.
native-spelling_dictionary_detail = Takes { $size }. Your messages are checked on this computer.
