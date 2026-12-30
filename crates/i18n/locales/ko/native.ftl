# Rust app additions. Draft translations; native-speaker screen review is pending.

# Context: application-owned interface text; do not translate paths or product names.
native-about_zuse = { -brand-name } 정보

# Context: application-owned interface text; do not translate paths or product names.
native-app_updates = 앱 업데이트

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests = 풀 리퀘스트

# Context: application-owned interface text; do not translate paths or product names.
native-all_pull_requests = 모든 풀 리퀘스트

# Context: application-owned interface text; do not translate paths or product names.
native-open_repository = 저장소 열기

# Context: application-owned interface text; do not translate paths or product names.
native-this_device = 이 기기

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_pull_requests = 풀 리퀘스트 새로 고침

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests_to_show = 표시할 풀 리퀘스트

# Context: application-owned interface text; do not translate paths or product names.
native-loading_pull_requests = 풀 리퀘스트 불러오는 중

# Context: application-owned interface text; do not translate paths or product names.
native-clear_search = 검색 지우기

# Context: application-owned interface text; do not translate paths or product names.
native-add_comment = 댓글 추가

# Context: application-owned interface text; do not translate paths or product names.
native-posting_comment = 댓글 게시 중

# Context: application-owned interface text; do not translate paths or product names.
native-choose_folder = 폴더 선택…

# Context: application-owned interface text; do not translate paths or product names.
native-no_repository_selected = 선택한 저장소 없음

# Context: application-owned interface text; do not translate paths or product names.
native-loading_history = 기록 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-finding_a_checkout = 체크아웃 찾는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-add_project_on_this_device = 이 기기에 프로젝트 추가

# Context: application-owned interface text; do not translate paths or product names.
native-set_up_dictation = 받아쓰기 설정

# Context: application-owned interface text; do not translate paths or product names.
native-none = 없음

# Context: application-owned interface text; do not translate paths or product names.
native-settings_sections = 설정 항목

# Context: application-owned interface text; do not translate paths or product names.
native-drop_here_to_unpin = 여기에 놓아 고정 해제

# Context: application-owned interface text; do not translate paths or product names.
native-later = 나중에

# Context: application-owned interface text; do not translate paths or product names.
native-start_fresh = 새로 시작

# Context: application-owned interface text; do not translate paths or product names.
native-fork_chat = 채팅 분기

# Context: transcript, tooltip of the pencil under a message you sent: the chat goes back to before it, and its text returns to the message box.
native-edit_from_here = 여기서부터 편집

# Context: dialog title before going back to an earlier message.
native-rewind_title = 여기서부터 편집할까요?

# Context: same dialog.
native-rewind_body = 채팅과 에이전트가 이 메시지 바로 전으로 돌아갑니다. 새로 보내기 전까지 실행 취소할 수 있습니다.

# Context: same dialog, when the agent is working.
native-rewind_stops_work = 에이전트가 아직 작업 중입니다. 작업이 중지됩니다.

# Context: same dialog, heading of a list of files. $count (number).
native-rewind_files_changed_plural =
    { $count ->
        [one] 그 이후 파일 1개가 변경됨
       *[other] 그 이후 파일 { $count }개가 변경됨
    }

# Context: same dialog, last line of that list. $count (number): files not named.
native-rewind_more_files_plural =
    { $count ->
        [one] 외 1개
       *[other] 외 { $count }개
    }

# Context: same dialog, under the list of files.
native-rewind_files_note = 파일을 되돌리면 직접 편집한 내용도 취소됩니다. 커밋, 푸시, 이 폴더 밖의 내용은 유지됩니다.

# Context: same dialog, button: go back and leave the files as they are now.
native-rewind_keep_files = 파일 유지

# Context: same dialog, button: go back and return the files to how they were before the message.
native-rewind_put_back = 파일 되돌리기

# Context: same dialog, button when files stay as they are.
native-rewind_go_back = 돌아가기

# Context: same dialog, why files can't be put back.
native-rewind_files_no_worktree = 파일은 지금 상태로 유지됩니다. Zuse는 워크트리에서만 파일을 되돌릴 수 있습니다.

# Context: same dialog, why files can't be put back.
native-rewind_files_shared = 다른 채팅이 이 워크트리를 사용 중이라 파일은 지금 상태로 유지됩니다.

# Context: same dialog, why files can't be put back. A Git merge or rebase stopped at conflicts.
native-rewind_files_conflicts = 병합 또는 리베이스가 끝나지 않아 파일은 지금 상태로 유지됩니다.

# Context: same dialog, why files can't be put back.
native-rewind_files_no_copy = 파일은 지금 상태로 유지됩니다. 이 메시지 이전의 사본이 없습니다.

# Context: composer tray, next to Undo. $count (number): sent messages removed from the chat.
native-rewind_went_back_plural =
    { $count ->
        [one] 메시지 1개 이전으로 돌아감
       *[other] 메시지 { $count }개 이전으로 돌아감
    }

# Context: composer tray, after "Went back 1 message": the files were put back as well.
native-rewind_files_too = 파일도 되돌렸습니다

# Context: notice after going back or undoing it. $names (string): file paths.
native-rewind_files_left = 그대로 둔 파일: { $names }

# Context: notice when an agent chat could not go back to an earlier message. $error (string): why.
native-rewind_failed = 돌아가지 못했습니다: { $error }

# Context: notice when going back could not be undone. $error (string): why.
native-rewind_undo_failed = 실행 취소하지 못했습니다: { $error }

# Context: application-owned interface text; do not translate paths or product names.
native-preview_generated_image = 생성된 이미지 미리 보기

# Context: application-owned interface text; do not translate paths or product names.
native-loading_generated_image = 생성된 이미지 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-generated_image_unavailable = 생성된 이미지를 사용할 수 없음

# Context: application-owned interface text; do not translate paths or product names.
native-loading_saved_conversation = 저장된 대화 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-notice = 알림

# Context: application-owned interface text; do not translate paths or product names.
native-voice_unavailable = 음성을 사용할 수 없음

# Context: application-owned interface text; do not translate paths or product names.
native-type_on_device = 기기에 입력…

# Context: application-owned interface text; do not translate paths or product names.
native-checking_this_host = 이 호스트 확인 중…

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agents_to_control_devices = 에이전트의 기기 제어 허용

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agent_control = 에이전트 제어 허용

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_device = 기기 준비 중…

# Context: application-owned interface text; do not translate paths or product names.
native-pull_request_sections = 풀 리퀘스트 항목

# Context: application-owned interface text; do not translate paths or product names.
native-open_review_comment_on_github = GitHub에서 검토 댓글 열기

# Context: application-owned interface text; do not translate paths or product names.
native-or_enter_a_website_address = 또는 웹사이트 주소 입력

# Context: application-owned interface text; do not translate paths or product names.
native-enter_a_website_address = 웹사이트 주소 입력

# Context: application-owned interface text; do not translate paths or product names.
native-go_to_address = 주소로 이동

# Context: application-owned interface text; do not translate paths or product names.
native-opens_in_your_default_browser = 기본 브라우저에서 열림

# Context: application-owned interface text; do not translate paths or product names.
native-unarchive_thread = 스레드 보관 해제

# Context: application-owned interface text; do not translate paths or product names.
native-loading_permissions = 권한 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-deny_this_action = 이 작업 거부

# Context: application-owned interface text; do not translate paths or product names.
native-allow_for_this_chat = 이 채팅에서 허용

# Context: application-owned interface text; do not translate paths or product names.
native-always_allow_in_this_project = 이 프로젝트에서 항상 허용

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules = 저장된 권한 규칙…

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules_c6bd67ad = 저장된 권한 규칙

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_chat_choices = 저장된 채팅 선택 새로 고침

# Context: application-owned interface text; do not translate paths or product names.
native-dictation = 받아쓰기

# Context: application-owned interface text; do not translate paths or product names.
native-microphone = 마이크

# Context: application-owned interface text; do not translate paths or product names.
native-shortcut = 단축키

# Context: application-owned interface text; do not translate paths or product names.
native-voice = 음성

# Context: application-owned interface text; do not translate paths or product names.
native-fuzzy_workspace_file_results = 작업 공간 파일 유사 검색 결과

# Context: application-owned interface text; do not translate paths or product names.
native-showing_the_first_200_matches = 처음 200개 결과 표시

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_file_tree = 작업 공간 파일 트리

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_files = 작업 공간 파일

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_now = 지금 새로 고침

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_workspace_files_now = 지금 작업 공간 파일 새로 고침

# Context: application-owned interface text; do not translate paths or product names.
native-keep_open = 열어 두기

# Context: application-owned interface text; do not translate paths or product names.
native-keep_editing = 계속 편집

# Context: application-owned interface text; do not translate paths or product names.
native-reload_from_disk = 디스크에서 다시 불러오기

# Context: application-owned interface text; do not translate paths or product names.
native-discard_reload = 버리고 다시 불러오기

# Context: application-owned interface text; do not translate paths or product names.
native-open_links_in_zuse = { -brand-name }에서 링크 열기

# Context: application-owned interface text; do not translate paths or product names.
native-conversation_width = 대화 너비

# Context: application-owned interface text; do not translate paths or product names.
native-background_zoom = 배경 확대

# Context: application-owned interface text; do not translate paths or product names.
native-apply = 적용

# Context: application-owned interface text; do not translate paths or product names.
native-close_background_adjustment = 배경 조정 닫기

# Context: application-owned interface text; do not translate paths or product names.
native-imported = 가져옴

# Context: application-owned interface text; do not translate paths or product names.
native-linked = 연결됨

# Context: application-owned interface text; do not translate paths or product names.
native-accent_color = 강조 색상

# Context: application-owned interface text; do not translate paths or product names.
native-match_wallpaper_colors = 배경 화면 색상에 맞추기

# Context: application-owned interface text; do not translate paths or product names.
native-glass = 유리

# Context: application-owned interface text; do not translate paths or product names.
native-new_thread_background = 새 스레드 배경

# Context: application-owned interface text; do not translate paths or product names.
native-wallpaper_folder = 배경 화면 폴더

# Context: application-owned interface text; do not translate paths or product names.
native-background_effect = 배경 효과

# Context: application-owned interface text; do not translate paths or product names.
native-check_permissions_again = 권한 다시 확인

# Context: application-owned interface text; do not translate paths or product names.
native-appshots = 앱 스크린샷

# Context: application-owned interface text; do not translate paths or product names.
native-capture = 캡처

# Context: application-owned interface text; do not translate paths or product names.
native-rename_device = 기기 이름 바꾸기

# Context: application-owned interface text; do not translate paths or product names.
native-other_devices = 다른 기기

# Context: application-owned interface text; do not translate paths or product names.
native-autosave = 자동 저장

# Context: application-owned interface text; do not translate paths or product names.
native-autosave_delay = 자동 저장 지연

# Context: application-owned interface text; do not translate paths or product names.
native-show_hidden_and_ignored_files = 숨긴 파일 및 무시된 파일 표시

# Context: application-owned interface text; do not translate paths or product names.
native-session_sounds = 세션 알림음

# Context: application-owned interface text; do not translate paths or product names.
native-task_completed = 작업 완료

# Context: application-owned interface text; do not translate paths or product names.
native-input_required = 입력 필요

# Context: application-owned interface text; do not translate paths or product names.
native-errors_and_disconnections = 오류 및 연결 끊김

# Context: application-owned interface text; do not translate paths or product names.
native-desktop_notifications = 데스크톱 알림

# Context: application-owned interface text; do not translate paths or product names.
native-agent_updates = 에이전트 업데이트

# Context: application-owned interface text; do not translate paths or product names.
native-only_when_in_the_background = 백그라운드에서만

# Context: application-owned interface text; do not translate paths or product names.
native-relay = 릴레이

# Context: application-owned interface text; do not translate paths or product names.
native-start_when_zuse_opens = { -brand-name }를 열 때 시작

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_when_zuse_opens = { -brand-name }를 열 때 릴레이 시작

# Context: application-owned interface text; do not translate paths or product names.
native-relay_url = 릴레이 URL

# Context: application-owned interface text; do not translate paths or product names.
native-host_credential = 호스트 자격 증명

# Context: application-owned interface text; do not translate paths or product names.
native-thread_naming = 스레드 이름 지정

# Context: Git panel: button beside a wand; a model writes the commit message, or the pull request's title and description.
native-git_write = 작성

# Context: Git panel: tooltip of the button that writes a commit message from the staged changes.
native-git_write_commit = 스테이징된 변경 사항으로 메시지 작성

# Context: Git panel: the same button when nothing is staged.
native-git_write_stage_first = 메시지를 작성하려면 변경 사항을 스테이징하세요

# Context: Git panel, Create pull request: tooltip of the button that writes both fields.
native-git_write_pull_request = 제목과 설명 작성

# Context: Git panel: written text took the place of what the person had typed. Followed by an Undo button.
native-git_write_replaced = 입력한 내용을 바꿨습니다.

# Context: Git panel: the reply could not be used.
native-git_write_failed = 텍스트를 읽을 수 없습니다. 다시 시도하세요.

# Context: Git panel: no text came in time.
native-git_write_timed_out = 작성하는 데 너무 오래 걸렸습니다. 다시 시도하세요.

# Context: Git panel, number of changed files. $count (number).
native-git_changes_plural =
    { $count ->
        [one] 변경 사항 1개
       *[other] 변경 사항 { $count }개
    }

# Context: Git panel, how many of the changed files are staged. $count (string).
native-git_staged = { $count }개 스테이징됨

# Context: Git panel, button that commits the staged files. $count (number).
native-git_commit_files_plural =
    { $count ->
        [one] 파일 1개 커밋
       *[other] 파일 { $count }개 커밋
    }

# Context: Create pull request, the base branch field while it is empty.
native-git_default_branch = 기본 브랜치

# Context: Create pull request, the button that opens it.
native-git_create = 만들기

# Context: Create pull request, link that shows a field for another base repository.
native-git_other_repository = 다른 저장소…

# Context: Diff tab, title when a branch has no changes. $base (string): branch it is compared with.
native-diff_nothing_new = { $base }와(과) 비교해 새로운 변경 사항이 없습니다

# Context: Diff tab, title when the branch itself is the base and has no changes. $base (string).
native-diff_nothing_new_on = { $base }에 새로운 변경 사항이 없습니다

# Context: Diff tab, line under the title when there are no changes.
native-diff_nothing_new_hint = 수정 사항과 커밋이 여기에 표시됩니다.

# Context: Diff tab, title when the working tree is clean.
native-diff_all_committed = 모두 커밋되었습니다

# Context: Diff tab, title when the latest turn changed no files.
native-diff_nothing_this_turn = 이번 턴에는 변경 사항이 없습니다

# Context: Diff tab, button under an empty view.
native-diff_show_branch = 브랜치 변경 사항 보기

# Context: Settings, General: heading for the short text Zuse writes itself.
native-writing = 글쓰기

# Context: Settings, General: the model that writes short text.
native-writing_model = 글쓰기 모델

# Context: Settings, General: under "Writing model".
native-writing_model_description = 스레드 이름을 정하고 커밋 메시지와 풀 리퀘스트를 작성합니다. 기본적으로 각 스레드의 에이전트가 작은 모델로 처리합니다.

# Context: Settings, General: the person's own instructions for written commit messages and pull requests.
native-git_instructions = 커밋 및 풀 리퀘스트 지침

# Context: Settings, General: under "Commit and pull request instructions".
native-git_instructions_description = 이 컴퓨터에서 Zuse가 커밋 메시지나 풀 리퀘스트를 작성할 때 따릅니다.

# Context: Settings, General: example instructions in the empty field.
native-git_instructions_placeholder = 예: Conventional Commits를 사용하고 설명은 짧게 쓰기.

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_naming_choice = 저장된 이름 지정 선택 새로 고침

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_folder = 이 폴더 사용

# Context: application-owned interface text; do not translate paths or product names.
native-use_the_default_worktree_location = 기본 워크트리 위치 사용

# Context: application-owned interface text; do not translate paths or product names.
native-choose_worktree_folder = 워크트리 폴더 선택

# Context: application-owned interface text; do not translate paths or product names.
native-custom_worktree_location = 사용자 지정 워크트리 위치

# Context: application-owned interface text; do not translate paths or product names.
native-retry_loading_accounts = 계정 불러오기 다시 시도

# Context: application-owned interface text; do not translate paths or product names.
native-delete_cloud_chat = 클라우드 채팅을 삭제할까요?

# Context: application-owned interface text; do not translate paths or product names.
native-copy_install_command = 설치 명령 복사

# Context: application-owned interface text; do not translate paths or product names.
native-retry_updates = 업데이트 다시 시도

# Context: application-owned interface text; do not translate paths or product names.
native-hosted_plugins = 호스팅 플러그인

# Context: application-owned interface text; do not translate paths or product names.
native-send_messages_with = 메시지 전송 방식

# Context: application-owned interface text; do not translate paths or product names.
native-compact_mode = 간결 모드

# Context: application-owned interface text; do not translate paths or product names.
native-compact_model_picker = 간결한 모델 선택기

# Context: application-owned interface text; do not translate paths or product names.
native-stop_agent_with_escape = Escape로 에이전트 중지

# Context: application-owned interface text; do not translate paths or product names.
native-stop_active_agent_with_escape = Escape로 활성 에이전트 중지

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer = 바로 조정

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer_description = Enter를 누르면 실행 중인 에이전트에 바로 보냅니다. Alt+Enter는 항상 대기열에 추가합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-steer_message = 메시지로 조정

# Context: application-owned interface text; do not translate paths or product names.
native-press_esc_again_to_clear = 지우려면 Esc를 한 번 더 누르세요

# Context: application-owned interface text; do not translate paths or product names.
native-draft_stashed = 초안을 보관했습니다

# Context: application-owned interface text; do not translate paths or product names.
native-stashed_drafts = 보관한 초안

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_stashed = 아직 보관한 초안이 없습니다

# Context: application-owned interface text; do not translate paths or product names.
native-search_sent_messages = 보낸 메시지 검색…

# Context: application-owned interface text; do not translate paths or product names.
native-sent_messages = 보낸 메시지

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_messages = 일치하는 메시지가 없습니다

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_to_search = 아직 보낸 메시지가 없습니다

# Context: application-owned interface text; do not translate paths or product names.
native-remove_attachments_before_stashing = 이 초안을 보관하기 전에 첨부 파일을 제거하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-emoji = 이모지

# Context: application-owned interface text; do not translate paths or product names.
native-open_pull_requests_in = 풀 리퀘스트를 열 위치

# Context: application-owned interface text; do not translate paths or product names.
native-move_chats_and_settings_from_electron = Electron에서 채팅 및 설정 이전

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron = Electron에서 가져오기

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron_f24edf6b = Electron에서 가져오기…

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_sync = 작업 공간 동기화

# Context: application-owned interface text; do not translate paths or product names.
native-delete_action = 작업 삭제

# Context: application-owned interface text; do not translate paths or product names.
native-drop_sessions_here = 여기에 세션 놓기

# Context: application-owned interface text; do not translate paths or product names.
native-switching = 전환 중…

# Context: application-owned interface text; do not translate paths or product names.
native-new_side_chat = 새 보조 채팅

# Context: application-owned interface text; do not translate paths or product names.
native-add_action = 작업 추가

# Context: application-owned interface text; do not translate paths or product names.

# Context: application-owned interface text; do not translate paths or product names.
native-open_voice = 음성 열기

# Context: application-owned interface text; do not translate paths or product names.
native-end_voice = 음성 종료

# Context: application-owned interface text; do not translate paths or product names.
native-create_private_github_repository = 비공개 GitHub 저장소 만들기

# Context: application-owned interface text; do not translate paths or product names.
native-clone_from_url = URL에서 복제

# Context: application-owned interface text; do not translate paths or product names.
native-load_more_repositories = 저장소 더 불러오기

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspace_details = 클라우드 작업 공간 세부 정보

# Context: application-owned interface text; do not translate paths or product names.
native-pause_workspace = 작업 공간 일시 중지

# Context: application-owned interface text; do not translate paths or product names.
native-copy_local_sync_folder = 로컬 동기화 폴더 복사

# Context: application-owned interface text; do not translate paths or product names.
native-retry_sync = 동기화 다시 시도

# Context: application-owned interface text; do not translate paths or product names.
native-view_options = 보기 옵션

# Context: application-owned interface text; do not translate paths or product names.
native-create_section = 섹션 만들기

# Context: application-owned interface text; do not translate paths or product names.
native-clear_project_filter = 프로젝트 필터 지우기

# Context: application-owned interface text; do not translate paths or product names.
native-filter_by_project = 프로젝트별 필터

# Context: application-owned interface text; do not translate paths or product names.
native-loading_locations = 위치 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-cleaning_up_local_files = 로컬 파일 정리 중…

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_project = 프로젝트 열기

# Context: application-owned interface text; do not translate paths or product names.
native-open_folder = 폴더 열기

# Context: application-owned interface text; do not translate paths or product names.
native-open_terminal = 터미널 열기

# Context: application-owned interface text; do not translate paths or product names.
native-loading_files = 파일 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-open_visual = 시각 자료 열기

# Context: application-owned interface text; do not translate paths or product names.
native-reopen_visual = 시각 자료 다시 열기

# Context: application-owned interface text; do not translate paths or product names.
native-opening_visual = 시각 자료 여는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_group = 대화형 그룹

# Context: application-owned interface text; do not translate paths or product names.
native-visual_tabs = 시각 자료 탭

# Context: application-owned interface text; do not translate paths or product names.
native-unsupported_visual_element = 지원되지 않는 시각 요소

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_canvas = 캔버스 준비 중…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_canvas = 대화형 캔버스

# Context: application-owned interface text; do not translate paths or product names.
native-end_call = 통화 종료

# Context: application-owned interface text; do not translate paths or product names.
native-resize_sidebar = 사이드바 크기 조정

# Context: application-owned interface text; do not translate paths or product names.
native-managed_by_this_computer = 이 컴퓨터에서 관리

# Context: application-owned interface text; do not translate paths or product names.
native-browse_folders = 폴더 찾아보기

# Context: application-owned interface text; do not translate paths or product names.
native-use_default = 기본값 사용

# Context: application-owned interface text; do not translate paths or product names.
native-loading_folders = 폴더 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-no_subfolders = 하위 폴더 없음

# Context: application-owned interface text; do not translate paths or product names.
native-enlarge_image = 이미지 확대

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_preview = 미리 보기 준비 중…

# Context: application-owned interface text; do not translate paths or product names.
native-could_not_render_this_preview = 이 미리 보기를 표시할 수 없습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-load_preview = 미리 보기 불러오기

# Context: application-owned interface text; do not translate paths or product names.
native-image_preview = 이미지 미리 보기

# Context: application-owned interface text; do not translate paths or product names.
native-review_interrupted_tools = 중단된 도구 검토

# Context: application-owned interface text; do not translate paths or product names.
native-copy_full_input = 전체 입력 복사

# Context: application-owned interface text; do not translate paths or product names.
native-authorize_retry_after_inspection = 검사 후 다시 시도 승인

# Context: application-owned interface text; do not translate paths or product names.
native-save_inspected_outcome = 검사한 결과 저장

# Context: application-owned interface text; do not translate paths or product names.
native-copy_page = 페이지 복사

# Context: application-owned interface text; do not translate paths or product names.
native-loading_tool_details = 도구 세부 정보 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_read = 읽기 다시 시도

# Context: application-owned interface text; do not translate paths or product names.
native-continue_in_browser = 브라우저에서 계속

# Context: application-owned interface text; do not translate paths or product names.
native-built_in = 기본 제공

# Context: application-owned interface text; do not translate paths or product names.
native-agent_actions = 에이전트 작업

# Context: application-owned interface text; do not translate paths or product names.
native-open_in_workspace = 작업 공간에서 열기

# Context: application-owned interface text; do not translate paths or product names.
native-web_preview = 웹 미리 보기

# Context: application-owned interface text; do not translate paths or product names.
native-loading_page = 페이지 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-delete_permanently = 영구 삭제

# Context: application-owned interface text; do not translate paths or product names.
native-saved_chats = 저장된 채팅

# Context: application-owned interface text; do not translate paths or product names.
native-no_threads_in_this_project = 이 프로젝트에 스레드 없음

# Context: application-owned interface text; do not translate paths or product names.
native-context_window_usage = 컨텍스트 창 사용량

# Context: application-owned interface text; do not translate paths or product names.
native-context = 컨텍스트

# Context: application-owned interface text; do not translate paths or product names.
native-window_used = 사용한 창

# Context: application-owned interface text; do not translate paths or product names.
native-preparing = 준비 중…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_selection = 소스 선택 다시 시도

# Context: application-owned interface text; do not translate paths or product names.
native-clear_selected_source = 선택한 소스 지우기

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_list = 소스 목록 다시 시도

# Context: application-owned interface text; do not translate paths or product names.
native-enable_plugin = 플러그인 사용

# Context: application-owned interface text; do not translate paths or product names.
native-back_to_settings = 설정으로 돌아가기

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_preset = 완료 알림음 프리셋

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_presets = 완료 알림음 프리셋

# Context: application-owned interface text; do not translate paths or product names.
native-return_to_controller = 컨트롤러로 돌아가기

# Context: application-owned interface text; do not translate paths or product names.
native-forget_paired_access = 페어링된 액세스 삭제

# Context: application-owned interface text; do not translate paths or product names.
native-waiting = 대기 중…

# Context: application-owned interface text; do not translate paths or product names.
native-copy_url = URL 복사

# Context: application-owned interface text; do not translate paths or product names.
native-local_stdio = 로컬(stdio)

# Context: application-owned interface text; do not translate paths or product names.
native-dismiss_archive_error = 보관 오류 닫기

# Context: application-owned interface text; do not translate paths or product names.
native-reduce_motion = 동작 줄이기

# Context: application-owned interface text; do not translate paths or product names.
native-motion = 동작

# Context: application-owned interface text; do not translate paths or product names.
native-pause_animations_in_background = 백그라운드에서 애니메이션 일시 중지

# Context: application-owned interface text; do not translate paths or product names.
native-provider_usage = 제공업체 사용량

# Context: application-owned interface text; do not translate paths or product names.
native-no_provider_accounts_yet = 아직 제공업체 계정 없음

# Context: application-owned interface text; do not translate paths or product names.
native-project_actions = 프로젝트 작업

# Context: application-owned interface text; do not translate paths or product names.
native-icon = 아이콘

# Context: application-owned interface text; do not translate paths or product names.
native-run_on_worktree_creation = 워크트리 생성 시 실행

# Context: application-owned interface text; do not translate paths or product names.
native-runs_on_new_worktrees = 새 워크트리에서 실행

# Context: application-owned interface text; do not translate paths or product names.
native-available_in_project_files = 프로젝트 파일에서 사용 가능

# Context: application-owned interface text; do not translate paths or product names.
native-review_and_import = 검토 및 가져오기

# Context: application-owned interface text; do not translate paths or product names.
native-loading_project_actions = 프로젝트 작업 불러오는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-account_actions = 계정 작업

# Context: application-owned interface text; do not translate paths or product names.
native-restore_draft = 초안 복원

# Context: application-owned interface text; do not translate paths or product names.
native-provider_update_policy = 제공업체 업데이트 정책

# Context: application-owned interface text; do not translate paths or product names.
native-open_on_github = GitHub에서 열기

# Context: application-owned interface text; do not translate paths or product names.
native-no_checks_reported = 보고된 검사 없음.

# Context: application-owned interface text; do not translate paths or product names.
native-no_pull_requests_in_this_view = 이 보기에 풀 리퀘스트가 없습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-check_host = 호스트 확인

# Context: application-owned interface text; do not translate paths or product names.
native-checked = 확인됨

# Context: application-owned interface text; do not translate paths or product names.
native-install_agent = 에이전트 설치

# Context: application-owned interface text; do not translate paths or product names.
native-local_synced = 로컬(동기화됨)

# Context: application-owned interface text; do not translate paths or product names.
native-title_model = 제목 모델

# Context: application-owned interface text; do not translate paths or product names.
native-follow_thread_agent = 스레드 에이전트 따르기

# Context: application-owned interface text; do not translate paths or product names.
native-latest_turn = 최근 턴

# Context: application-owned interface text; do not translate paths or product names.
native-history = 기록

# Context: application-owned interface text; do not translate paths or product names.
native-checking_changes = 변경 사항 확인 중…

# Context: application-owned interface text; do not translate paths or product names.
native-agent_provider_updates = 에이전트 제공업체 업데이트

# Context: application-owned interface text; do not translate paths or product names.
native-review = 검토

# Context: application-owned interface text; do not translate paths or product names.
native-new_messages_join_the_queue = 새 메시지는 대기열에 추가됩니다

# Context: application-owned interface text; do not translate paths or product names.
native-attach_images_or_files = 이미지 또는 파일 첨부

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_connections = 플러그인 및 연결

# Context: application-owned interface text; do not translate paths or product names.
native-sessions = 세션

# Context: application-owned interface text; do not translate paths or product names.
native-folder_on_connected_host = 연결된 호스트의 폴더

# Context: application-owned interface text; do not translate paths or product names.
native-use_folder = 폴더 사용

# Context: application-owned interface text; do not translate paths or product names.
native-delete_image = 이미지 삭제

# Context: application-owned interface text; do not translate paths or product names.
native-view_boxd_build_logs = boxd 빌드 로그 보기

# Context: application-owned interface text; do not translate paths or product names.
native-no_image_builds_yet = 아직 이미지 빌드가 없습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-runtime = 런타임

# Context: application-owned interface text; do not translate paths or product names.
native-your_account_plugins_are_available_when_you_sign_in_with_the_same_zuse_account = 동일한 { -brand-name } 계정으로 로그인하면 계정 플러그인을 사용할 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-electron_only_preferences_were_preserved_with_the_backup_they_have_not_been_appl_1276c192 = Electron 전용 환경설정은 백업에 보존되었으며 GPUI 설정으로 적용되지 않았습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_are_backed_up_command_based_electron_plugins_are_not_ye_76dff728 = 로컬 플러그인 정의가 백업되었습니다. 명령 기반 Electron 플러그인은 아직 GPUI에서 지원되지 않습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-you_can_retry_an_interrupted_import_without_duplicating_chats = 중단된 가져오기를 다시 시도해도 채팅이 중복되지 않습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-looking_for_electron_data = Electron 데이터 찾는 중…

# Context: application-owned interface text; do not translate paths or product names.
native-no_electron_profile_was_detected_on_this_computer = 이 컴퓨터에서 Electron 프로필을 찾지 못했습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_will_be_backed_up_command_based_electron_plugins_are_no_37441bc7 = 로컬 플러그인 정의가 백업됩니다. 명령 기반 Electron 플러그인은 아직 GPUI에서 지원되지 않습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-imported_settings_replace_matching_gpui_preferences_other_gpui_preferences_stay_3e190ea2 = 가져온 설정은 해당 GPUI 환경설정을 대체합니다. 다른 GPUI 환경설정은 유지됩니다.

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_participants_you_can_type_any_username = 일치하는 참여자가 없습니다. 원하는 @username을 입력할 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-inspect_the_tool_and_its_effects_before_authorizing_a_retry_saving_a_review_does_e9dcec1f = 다시 시도를 승인하기 전에 도구와 그 영향을 확인하세요. 검토를 저장해도 아무 작업도 실행되지 않습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-no_uncertain_tool_outcomes_remain = 결과가 불확실한 도구 작업이 남아 있지 않습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-let_agents_inspect_and_interact_with_the_device_in_this_chat = 이 채팅에서 에이전트가 기기를 검사하고 조작할 수 있도록 허용합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-checking_simulator_tools_on_the_chat_s_host = 채팅 호스트의 시뮬레이터 도구 확인 중…

# Context: application-owned interface text; do not translate paths or product names.
native-your_app_right_beside_your_chat = 채팅 바로 옆에서 앱 사용

# Context: application-owned interface text; do not translate paths or product names.
native-run_an_ios_simulator_or_android_emulator_on_this_chat_s_host = 이 채팅의 호스트에서 iOS Simulator 또는 Android 에뮬레이터를 실행합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh = 기기를 찾지 못했습니다. Xcode에서 시뮬레이터를 만들거나 Android Studio에서 AVD를 만든 후 새로 고침하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-inline_review_threads_are_unavailable_refresh_or_open_this_pull_request_on_githu_857cf31e = 인라인 검토 스레드를 사용할 수 없습니다. 새로 고침하거나 GitHub에서 이 풀 리퀘스트를 열어 확인하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-localhost_opens_on_this_device_open_a_detected_preview_from_a_new_tab_to_reach_y_6c40a9dc = Localhost는 이 기기에서 열립니다. 감지된 미리 보기를 새 탭에서 열어 다른 기기에 접속하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_permissions_yet_choose_always_allow_on_an_approval_prompt_to_save_one = 아직 저장된 권한이 없습니다. 승인 요청에서 항상 허용을 선택하면 저장됩니다.

# Context: application-owned interface text; do not translate paths or product names.
native-only_allow_once_is_available_for_this_request = 이 요청에서는 한 번만 허용을 선택할 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-large_file_preview_is_truncated_and_read_only = 큰 파일의 미리 보기는 잘려 표시되며 읽기 전용입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-zuse_finds_light_and_dark_variants_automatically = { -brand-name }가 밝은 버전과 어두운 버전을 자동으로 찾습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-themes_colors_fonts_and_motion_for_this_app = 이 앱의 테마, 색상, 글꼴 및 동작입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_your_system_or_pin_a_light_or_dark_scheme = 시스템을 따르거나 밝은 테마 또는 어두운 테마를 고정합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-capture_an_app_window_and_attach_it_to_a_chat = 앱 창을 캡처하여 채팅에 첨부합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_new_chats_start = 새 채팅을 시작하는 방식을 선택합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_computer_from_your_phone_a_browser_or_another_computer = 휴대전화, 브라우저 또는 다른 컴퓨터에서 이 컴퓨터를 사용합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-how_the_file_editor_saves_wraps_and_lists_files = 파일 편집기의 저장, 줄 바꿈 및 파일 표시 방식입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_when_zuse_alerts_you_about_agent_activity = { -brand-name }가 에이전트 활동을 알리는 시점을 선택합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_once_to_save_its_configuration = 릴레이를 한 번 시작하여 구성을 저장하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-leave_both_fields_blank_to_resume_the_saved_relay = 두 필드를 모두 비워 두면 저장된 릴레이를 재개합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-private_token_file_on_this_computer = 이 컴퓨터의 비공개 토큰 파일입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-name_threads_with_the_session_agent = 세션 에이전트로 스레드 이름 지정

# Context: application-owned interface text; do not translate paths or product names.
native-retry_thread_naming_settings = 스레드 이름 지정 설정 다시 시도

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_defaults_and_your_personal_app_preferences = 작업 공간 기본값 및 개인 앱 환경설정입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_a_newer_version_of_zuse = { -brand-name }의 새 버전이 있는지 확인합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-updates_itself_from_package_manager = { $manager }(으)로 설치되었습니다. { -brand-name }는 스스로 업데이트하며 brew upgrade도 사용할 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager = { $manager }(으)로 설치되었습니다. 업데이트 명령: { $command }

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager_steps = { -brand-name }를 { $manager }(으)로 설치했습니다. 업데이트하려면 터미널에서 { $command }을(를) 실행하세요. 새 버전이 올라오기까지 며칠 걸릴 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-copy_update_command = 명령 복사

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on = 각 제공업체의 설치, 로그인 및 사용 중인 구독을 확인합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-only_workspace_administrators_can_manage_these_connections = 작업 공간 관리자만 이 연결을 관리할 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat = 카탈로그의 도구를 연결하면 에이전트가 모든 채팅에서 사용할 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace = 채팅에서 플러그인을 처음 사용할 때 적용됩니다. 기존 플러그인 세션의 작업 공간은 유지됩니다.

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat = 플러그인을 통해 에이전트가 모든 채팅에서 기존 도구에 접근할 수 있습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-this_workspace_is_on_another_computer = 이 작업 공간은 다른 컴퓨터에 있습니다

# Context: application-owned interface text; do not translate paths or product names.
native-group_sessions_however_you_like = 원하는 대로 세션 그룹화

# Context: application-owned interface text; do not translate paths or product names.
native-choose_a_known_repository_or_enter_a_path_on_the_engine_host = 알려진 저장소를 선택하거나 엔진 호스트의 경로를 입력하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_file_preview_editing_is_disabled = 부분 파일 미리 보기 · 편집 비활성화

# Context: application-owned interface text; do not translate paths or product names.
native-choose_where_new_worktrees_are_created_on_this_computer_existing_threads_keep_th_3906f74d = 이 컴퓨터에서 새 워크트리를 만들 위치를 선택합니다. 기존 스레드는 현재 폴더를 유지합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-local_storage_for_new_agent_worktrees = 새 에이전트 워크트리를 위한 로컬 저장소입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_read_or_change_this_computer_s_worktree_location = 이 컴퓨터의 워크트리 위치를 읽거나 변경하려면 다시 연결하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-this_folder_has_more_entries_enter_a_specific_path_to_open_it = 이 폴더에 항목이 더 있습니다. 열려면 구체적인 경로를 입력하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-remove_this_thread_from_the_workspace_this_cannot_be_undone_here_project_files_are_kept = 이 스레드를 작업 공간에서 제거할까요? 여기서는 되돌릴 수 없습니다. 프로젝트 파일은 유지됩니다.

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_manage_this_thread = 이 스레드를 관리하려면 다시 연결하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-this_thread_is_no_longer_in_the_workspace = 이 스레드는 더 이상 작업 공간에 없습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-saved_variables_will_be_cleared = 저장된 변수가 지워집니다.

# Context: application-owned interface text; do not translate paths or product names.
native-detailed_output_is_unavailable_for_this_result = 이 결과의 자세한 출력을 사용할 수 없습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-embedded_pages_are_unavailable_in_this_browser_open_the_url_in_a_new_tab = 이 브라우저에서는 삽입된 페이지를 사용할 수 없습니다. URL을 새 탭에서 여세요.

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_running_project_preview_above_or_enter_a_website_address = 위에서 실행 중인 프로젝트 미리 보기를 열거나 웹사이트 주소를 입력하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-project_proxy_urls_are_local_to_the_execution_computer_use_a_published_url_from_f4d971d6 = 프로젝트 프록시 URL은 실행 컴퓨터에서만 사용할 수 있습니다. 이 브라우저에서는 게시된 URL을 사용하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-this_permanently_removes_all_conversations_cloud_files_and_recovery_backups_for_cb2de551 = 이 채팅의 모든 대화, 클라우드 파일 및 복구 백업이 영구 삭제됩니다. 되돌릴 수 없습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-push_this_branch_first_blank_base_and_repository_use_hosted_defaults = 먼저 이 브랜치를 푸시하세요. 기준 브랜치와 저장소가 비어 있으면 호스팅 기본값을 사용합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_status_actions_are_unavailable = 상태가 불완전하여 작업을 사용할 수 없습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-save_local_edits_before_returning_to_your_controller = 컨트롤러로 돌아가기 전에 로컬 편집 내용을 저장하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-this_reloads_the_tab_save_local_drafts_first = 탭이 다시 로드됩니다. 먼저 로컬 초안을 저장하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_the_app_animates = 앱의 애니메이션 방식을 선택합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_system_motion_preferences_keep_animations_still_or_allow_motion = 시스템 동작 환경설정을 따르거나 애니메이션을 멈추거나 허용합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-keep_animations_still_while_the_app_is_out_of_focus = 앱에 포커스가 없을 때 애니메이션을 멈춥니다.

# Context: application-owned interface text; do not translate paths or product names.
native-usage_and_plan_information_reported_by_your_signed_in_agents = 로그인한 에이전트가 보고한 사용량 및 요금제 정보입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-sign_in_to_an_agent_to_see_its_plan_and_usage_here = 에이전트에 로그인하면 여기에 요금제와 사용량이 표시됩니다.

# Context: application-owned interface text; do not translate paths or product names.
native-save_commands_for_this_project_and_run_them_in_the_selected_thread_s_checkout = 이 프로젝트의 명령을 저장하고 선택한 스레드의 체크아웃에서 실행합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_thread_in_a_project_to_manage_its_actions = 프로젝트의 스레드를 열어 작업을 관리하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-commands_run_only_when_you_choose_run_or_when_enabled_for_new_worktrees = 명령은 실행을 선택하거나 새 워크트리에 대해 활성화한 경우에만 실행됩니다.

# Context: application-owned interface text; do not translate paths or product names.
native-run_this_setup_command_when_a_new_worktree_is_created = 새 워크트리가 생성될 때 이 설정 명령을 실행합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_actions_yet_add_a_command_or_import_one_below = 아직 저장된 작업이 없습니다. 아래에서 명령을 추가하거나 가져오세요.

# Context: application-owned interface text; do not translate paths or product names.
native-read_only_preview_restore_this_chat_to_continue_working = 읽기 전용 미리 보기입니다. 계속 작업하려면 이 채팅을 복원하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-usage_not_reported_for_this_account = 이 계정의 사용량이 보고되지 않았습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-recovered_drafts_review_chat_and_queue_before_restoring = 복구된 초안 · 복원 전에 채팅과 대기열 확인

# Context: application-owned interface text; do not translate paths or product names.
native-choose_which_agent_and_model_automatically_name_new_threads_on_this_computer = 이 컴퓨터에서 새 스레드의 이름을 자동으로 지정할 에이전트와 모델을 선택합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_the_thread_s_agent_or_choose_a_specific_model_this_does_not_change_your_chat_model = 스레드의 에이전트를 따르거나 특정 모델을 선택합니다. 채팅 모델은 변경되지 않습니다.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_snapshot_refresh_to_check_for_more_changes = 부분 스냅샷입니다. 새로 고침하여 추가 변경 사항을 확인하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-this_removes_the_saved_cloud_image_and_stops_its_storage_charges_existing_worksp_8658360a = 저장된 클라우드 이미지를 제거하고 저장 요금 부과를 중단합니다. 기존 작업 공간, 대화 및 파일은 유지됩니다. 새 작업 공간을 시작하기 전에 다른 이미지를 빌드하세요.

# Context: application-owned interface text; do not translate paths or product names.
native-undo = 실행 취소

# Context: application-owned interface text; do not translate paths or product names.
native-redo = 다시 실행

# Context: application-owned interface text; do not translate paths or product names.
native-cut = 잘라내기

# Context: application-owned interface text; do not translate paths or product names.
native-paste = 붙여넣기

# Context: application-owned interface text; do not translate paths or product names.
native-select_all = 모두 선택

# Context: application-owned interface text; do not translate paths or product names.
native-hide_zuse = { -brand-name } 숨기기

# Context: application-owned interface text; do not translate paths or product names.
native-hide_others = 다른 항목 숨기기

# Context: application-owned interface text; do not translate paths or product names.
native-show_all = 모두 표시

# Context: application-owned interface text; do not translate paths or product names.
native-quit_zuse = { -brand-name } 종료

# Context: application-owned interface text; do not translate paths or product names.
native-minimize = 최소화

# Context: application-owned interface text; do not translate paths or product names.
native-zoom = 확대

# Context: application-owned interface text; do not translate paths or product names.
native-close_window = 창 닫기

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_system = 모양: 시스템

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_light = 모양: 밝게

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_dark = 모양: 어둡게

# Context: application-owned interface text; do not translate paths or product names.
native-services = 서비스

# Context: application-owned interface text; do not translate paths or product names.
native-loading_diff = 차이점 불러오는 중

# Context: application-owned interface text; do not translate paths or product names.
native-merging = 병합 중

# Context: application-owned interface text; do not translate paths or product names.
native-requirements = 요구 사항

# Context: application-owned interface text; do not translate paths or product names.
native-load_more = 더 불러오기…

# Context: application-owned interface text; do not translate paths or product names.
native-discard_changes = 변경 사항 버리기

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_updates = 업데이트 확인

# Context: application-owned interface text; do not translate paths or product names.
native-usage_appears_after_the_first_response = 첫 응답 후 사용량이 표시됩니다.

# Context: application-owned interface text; do not translate paths or product names.
native-agent_access = 에이전트 액세스

# Context: application-owned interface text; do not translate paths or product names.
native-delete_saved_image = 저장된 이미지를 삭제할까요?

# Context: application-owned interface text; do not translate paths or product names.
native-previous_builds = 이전 빌드

# Context: application-owned interface text; do not translate paths or product names.
native-light = 밝게

# Context: application-owned interface text; do not translate paths or product names.
native-dark = 어둡게

# Context: application-owned interface text; do not translate paths or product names.
native-keyboard_shortcuts_for_the_browser_workspace = 브라우저 작업 공간의 키보드 단축키입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e = 각 제공업체의 설치, 로그인 및 사용 중인 구독을 확인합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-your_zuse_account_and_the_tools_shared_across_your_agents = { -brand-name } 계정 및 에이전트 간에 공유되는 도구입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-provider_accounts_plans_and_current_usage = 제공업체 계정, 요금제 및 현재 사용량입니다.

# Context: application-owned interface text; do not translate paths or product names.
native-read_saved_conversations_or_restore_them_to_your_workspace = 저장된 대화를 읽거나 작업 공간으로 복원합니다.

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces_beta = 클라우드 작업 공간(베타)

# Context: application-owned interface text; do not translate paths or product names.
native-no_other_computers_yet = 아직 다른 컴퓨터 없음

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces = 클라우드 작업 공간

# Context: application-owned interface text; do not translate paths or product names.
native-accounts_usage = 계정 및 사용량

# Context: application-owned interface text; do not translate paths or product names.
native-connect_github_and_your_coding_agents_then_keep_work_running_when_this_app_is_closed = GitHub 및 코딩 에이전트를 연결하면 앱이 닫힌 후에도 작업을 계속할 수 있습니다.

# Product name remains unchanged in every language.
-brand-name = Zuse

# Label, accessibility name and preview notice belong to the language control.
native-language_settings = { common-language }
    .aria-label = { common-language }
    .description = { common-draftNotice }

# Context: application-owned interface text.
native-partial_changes = 부분 스냅샷입니다. 일부 변경 사항을 불러오지 못했습니다.

# Context: application-owned interface text.
native-copy_checkout = 체크아웃 명령 복사

# Context: application-owned interface text.
native-base_conflicts = GitHub에서 기준 브랜치와의 충돌을 보고했습니다.

# Context: application-owned interface text.
native-forked_from = 분기 원본

# Context: application-owned interface text.
native-up = 상위로

# Context: application-owned interface text.
native-drop_to_mention = 놓아서 언급

# Context: application-owned interface text.
native-in_home = 홈 폴더 내

# Context: application-owned interface text.
native-current = 현재

# Context: application-owned interface text.
native-agent_options = 에이전트 옵션

# Context: new-chat landing screen and local account status.
native-what_build_today = 오늘은 무엇을 만들어 볼까요?

# Context: new-chat landing screen and local account status.
native-what_build_in = { $name }에서 무엇을 만들어 볼까요?

# Context: new-chat landing screen and local account status.
native-start_conversation_shortcut = Cmd/Ctrl N으로 대화 시작

# Context: new-chat landing screen and local account status.
native-archived_threads = 보관된 스레드

# Context: new-chat landing screen and local account status.
native-no_matching_threads = 일치하는 스레드 없음

# Context: new-chat landing screen and local account status.
native-try_title_project_branch = 제목, 프로젝트 또는 브랜치로 검색해 보세요

# Context: new-chat landing screen and local account status.
native-composer_placeholder = 무엇이든 해보세요…

# Context: new-chat landing screen and local account status.
native-agent_default = 에이전트 기본값

# Context: new-chat landing screen and local account status.
native-reconnecting = 엔진에 다시 연결 중…

# Context: new-chat landing screen and local account status.
native-loading_account = 계정 불러오는 중…

# Context: new-chat landing screen and local account status.
native-account_unavailable = 계정을 사용할 수 없음

# Context: new-chat landing screen and local account status.
native-reconnect_account = 이 컴퓨터를 다시 연결하여 저장된 계정 세션을 불러오세요.

# Context: new-chat landing screen and local account status.
native-local_workspace = 로컬 작업 공간

# Context: new-chat landing screen and local account status.
native-no_messages_archived = 이 보관된 채팅에 메시지가 없습니다.

# Labels for conversation and composer keyboard commands.
native-shortcut_previous_message = 이전 보낸 메시지
native-shortcut_next_message = 다음 보낸 메시지
native-shortcut_queue_message = 메시지 대기열에 추가
native-shortcut_delete_line_start = 줄 시작까지 삭제
native-shortcut_delete_line_end = 줄 끝까지 삭제
native-shortcut_delete_word = 이전 단어 삭제
native-shortcut_stop_agent = 에이전트 중지(두 번 누르기)
native-shortcut_show_shortcuts = 키보드 단축키
native-shortcut_sensitive_text = 민감한 텍스트 표시 또는 숨기기
native-shortcut_find_in_chat = 채팅에서 찾기
native-shortcut_model_picker = 모델 선택 열기
native-shortcut_reasoning = 추론 수준 전환
native-shortcut_fast_mode = 빠른 모드 전환
native-shortcut_tool_details = 도구 세부 정보 펼치기/접기
native-shortcut_task_list = 작업 목록 전환
native-shortcut_stop_background = 백그라운드 작업 중지
native-shortcut_yank = 삭제한 텍스트 붙여넣기
native-shortcut_yank_pop = 삭제한 텍스트 순환
native-shortcut_stash = 초안 보관
native-shortcut_history = 보낸 메시지 검색

# Context: composer add menu and plan mode toggle.
native-composer_add_to_message = 메시지에 추가

# Context: composer add menu and plan mode toggle.
native-composer_attach_images = 이미지 첨부

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_description = 파일을 변경하지 않고 살펴보고 제안합니다.

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_unavailable = 이 에이전트에서는 사용할 수 없습니다

# Context: composer add menu and plan mode toggle.
native-composer_plan_chip = 계획

# Context: composer add menu and plan mode toggle.
native-composer_cloud_plan_unavailable = 계획 모드는 클라우드 실행에서 사용할 수 없습니다. 시작하기 전에 끄세요.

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
native-whats_new_summary = 새 기능 { $added } · 개선 { $changed } · 수정 { $fixed }

# Context: "What's new" dialog primary button; closes it and hides the sidebar card for this version.
native-whats_new_got_it = 확인

# Context: "What's new" dialog footer link to the website changelog with every release.
native-whats_new_all_releases = 모든 릴리스

# Context: "What's new" dialog footer button; opens this release's full notes on the website changelog.
native-whats_new_full_release = 전체 릴리스 노트

# Context: "What's new" dialog footer, shows the next newer release.
native-whats_new_next = 다음

# Context: "What's new" dialog footer, accessible label for the button showing the previous (older) release.
native-whats_new_previous = 이전

# Context: "What's new" dialog, link to the rest of a release's notes. $count (number): changes not listed.
native-whats_new_more_plural =
    { $count ->
        [one] 변경 사항 1개 더 보기
       *[other] 변경 사항 { $count }개 더 보기
    }

# Context: tooltip on the close button of the sidebar "What's new" card.
native-whats_new_dismiss = 닫기

# Context: accessible label of the sidebar "What's new" card. $version (string): release version.
native-whats_new_open = Zuse { $version }의 새로운 기능 열기

# Context: app menu item under "Check for Updates", opens the release notes dialog for this version.
native-whats_new_menu = 새로운 기능





# Context: composer tray, Background work row: running subagents. $count (number).
native-background_work_agents_plural =
    { $count ->
        [one] 에이전트 1개
       *[other] 에이전트 { $count }개
    }

# Context: composer tray, Background work row: running background processes. $count (number).
native-background_work_tasks_plural =
    { $count ->
        [one] 작업 1개
       *[other] 작업 { $count }개
    }

# Context: composer tray, accessible label of the Background work row while collapsed.
native-background_work_expand = 백그라운드 작업 보기

# Context: composer tray, accessible label of the Background work row while expanded.
native-background_work_collapse = 백그라운드 작업 숨기기

# Context: composer tray, accessible label of a running subagent row; opens its transcript.
native-background_work_open_agent = 에이전트 열기

# Context: composer, caption under an attached context card's title (for example a pull request under review).
native-context_for_message = 이 메시지의 컨텍스트

# Context: Settings, Storage: line under the page title.
native-storage_description = Zuse가 이 컴퓨터에 보관하는 항목을 확인하고 필요 없는 것을 제거하세요.

# Context: Settings, Storage: heading over what Zuse keeps on disk. $size (string): total, e.g. 9.2 GB.
native-storage_used = Zuse 사용량: { $size }

# Context: Settings, Storage: under the heading. $size (string): free space on the disk.
native-storage_free = 이 디스크의 여유 공간: { $size }

# Context: Settings, Storage: under the Worktrees row.
native-storage_worktrees_detail = 보관하지 않은 채팅의 폴더

# Context: Settings, Storage: row for files saved from archived chats.
native-storage_archives = 보관된 파일

# Context: Settings, Storage: under that row.
native-storage_archives_detail = 보관된 채팅에서 저장한, Git에 없는 파일

# Context: Settings, Storage: row for the saved starting point of each chat's latest turn.
native-storage_turns = 최근 변경 사항

# Context: Settings, Storage: under that row.
native-storage_turns_detail = 변경 사항 보기에 쓰이는 각 채팅의 최근 턴 시작 상태

# Context: Settings, Storage: row for the conversations themselves.
native-storage_chats = 채팅

# Context: Settings, Storage: under that row.
native-storage_chats_detail = 메시지와 채팅 기록

# Context: Settings, Storage: heading of the automatic cleanup card.
native-storage_cleanup = 자동 정리

# Context: Settings, Storage: label of the age menu.
native-storage_limit = 보관된 채팅에서 큰 파일 제거

# Context: Settings, Storage: under the age menu's label.
native-storage_limit_detail = 채팅, 코드, 작은 파일은 유지됩니다. 저장소 복사본과 데이터베이스는 직접 제거할 때만 제거됩니다.

# Context: Settings, Storage: age menu, off.
native-storage_never = 안 함

# Context: Settings, Storage: age menu. $count (number): days after the chat was archived.
native-storage_days_plural =
    { $count ->
       *[other] { $count }일 후
    }

# Context: Settings, Storage: heading over the list of archives with large files.
native-storage_large = 보관된 채팅의 큰 파일

# Context: Settings, Storage: under that heading.
native-storage_large_detail = 제거하지 않으면 채팅을 복원할 때 함께 돌아옵니다.

# Context: Settings, Storage: shown instead of the list.
native-storage_empty = 보관된 채팅에 큰 파일이 없습니다.

# Context: Settings, Storage: title of an archive whose chat is not known.
native-storage_unknown = 알 수 없는 채팅

# Context: Settings, Storage: button removing every listed large file.
native-storage_remove_all = 모두 제거

# Context: Settings, Storage: button removing one file, or an archive's files.
native-storage_remove = 제거

# Context: Settings, Storage: button showing more archives.
native-storage_show_more = 더 보기

# Context: Settings, Storage: dialog title. $size (string): what will be freed.
native-storage_confirm = { $size }의 파일을 제거할까요?

# Context: Settings, Storage: dialog text.
native-storage_confirm_body = 복구할 수 없습니다. 채팅, 코드, 작은 파일은 유지됩니다.

# Context: Settings, Storage: dialog warning for repository copies and databases.
native-storage_confirm_work = 다른 곳에 저장되지 않은 작업이 있을 수 있습니다.

# Context: Settings, Storage: dialog title when choosing an age limit.
native-storage_confirm_limit = 큰 파일을 자동으로 제거할까요?

# Context: Settings, Storage: dialog text. $size (string): what is removed right away.
native-storage_confirm_limit_now = 지금 { $size }를 제거하고, 이후 보관 항목이 이 기간에 도달하면 더 제거합니다. 제거한 파일은 복구할 수 없습니다. 채팅, 코드, 작은 파일은 유지됩니다.

# Context: menu of Zuse's icon in the macOS menu bar or the Windows or Linux tray.
# Heading over the chats and Interns waiting for the user's answer or approval.
native-tray_needs_you = 응답 필요

# Context: tray menu, heading over the chats whose agent is running.
native-tray_working = 작업 중

# Context: tray menu, heading over the chats used last.
native-tray_recent = 최근

# Context: tray menu, last row under a heading, opens Zuse. $count (number): chats left out.
native-tray_more_plural =
    { $count ->
        [one] 1개 더…
       *[other] { $count }개 더…
    }

# Context: tray menu, a chat that has no title yet.
native-tray_untitled_chat = 제목 없는 채팅

# Context: tray menu, captures the window in front and adds it to a chat.
native-tray_capture_appshot = 앱 스크린샷 찍기…

# Context: tray menu while Appshots are turned off, opens their settings.
native-tray_set_up_appshots = 앱 스크린샷 설정…

# Context: tray menu, shows Zuse's window.
native-tray_open_zuse = { -brand-name } 열기

# Context: notification shown once, when the last window closes and Zuse stays in the tray.
native-tray_still_running = { -brand-name }가 계속 실행 중입니다

# Context: text of the same notification.
native-tray_still_running_body = 에이전트가 계속 작업합니다. 트레이 아이콘에서 { -brand-name }를 열거나 종료하세요.

# Context: Settings, Storage: kind of file, an application.
native-storage_app = 앱

# Context: Settings, Storage: kind of file.
native-storage_installer = 설치 프로그램

# Context: Settings, Storage: kind of file.
native-storage_test_results = 테스트 결과

# Context: Settings, Storage: kind of file, a code library bundle.
native-storage_framework = 프레임워크

# Context: Settings, Storage: kind of file, such as a zip.
native-storage_compressed = 압축 파일

# Context: Settings, Storage: kind of folder, a Git repository.
native-storage_repository = 저장소 복사본

# Context: Settings, Storage: kind of file.
native-storage_database = 데이터베이스

# Context: Settings, Storage: kind of file, anything else.
native-storage_file = 파일

# Context: Settings, Storage: while sizes are read.
native-storage_measuring = 측정 중…

# Context: Settings, Storage: the selected computer runs an older version.
native-storage_outdated = 저장 공간을 보려면 이 컴퓨터의 Zuse를 업데이트하세요.

# Context: Settings, General: switch that covers sensitive text on screen.
native-hide_sensitive_text = 민감한 텍스트 숨기기

# Context: Settings, General: under that switch.
native-hide_sensitive_text_detail = 화면을 공유하거나 녹화하는 동안 키, 비밀번호, 이메일 및 IP 주소, 금액을 가립니다. 복사와 전송에는 실제 텍스트가 사용됩니다.

# Context: tooltip of the button in the window's corner while that switch is on. It turns the switch off.
native-show_sensitive_text = 민감한 텍스트 표시

# Context: in the middle of a window that is covered as a whole while that switch is on, above the button that turns the switch off.
native-window_covered = 민감한 텍스트를 숨기는 동안 이 창은 가려집니다.

native-compact_idle_group = 긴 채팅

native-compact_idle = 긴 Claude 채팅 압축

native-compact_idle_detail = 한동안 쉬었다 돌아오면 Claude가 긴 채팅을 다시 읽어야 해서 느리고 요금제 사용량도 늘어납니다. 압축하면 채팅이 요약으로 바뀌며, 압축에도 요금제 사용량이 조금 듭니다.

native-compact_idle_on_return = 돌아왔을 때

native-compact_idle_before_expiry = 캐시가 만료되기 전

native-compact_idle_never = 안 함

native-compact_idle_on_return_detail = Claude의 캐시에서 채팅이 사라지면 메시지 입력란에 압축 버튼이 나타납니다.

native-compact_idle_before_expiry_detail = 캐시가 만료되기 직전에 Zuse가 쉬고 있는 채팅을 압축합니다. 마지막 턴 이후 구독은 약 1시간, API 키는 5분입니다.

native-compact_offer = 압축

native-compact_confirm = 이 채팅을 압축할까요?

native-compact_confirm_detail = Claude의 캐시에 없어서 다음 메시지에서 전체를 다시 읽어야 합니다. 압축하면 Claude는 요약만 유지하며, 요금제 사용량을 조금 씁니다. 메시지는 여기에 그대로 남습니다.

native-keep_awake_group = 절전

native-keep_awake = 이 컴퓨터를 절전 모드로 전환하지 않기

native-keep_awake_detail = 채팅이 작업하는 동안 절전 모드로 전환되지 않습니다. 화면은 꺼질 수 있습니다. 덮개를 닫거나 절전을 선택하면 절전 모드로 전환됩니다.

native-keep_awake_plugged_in = 전원에 연결된 동안

native-keep_awake_always = 항상

native-keep_awake_never = 안 함

native-keep_awake_for_chat = "{ $chat }" 때문에 절전 모드로 전환되지 않음

native-keep_awake_for_chats_plural =
    { $count ->
       *[other] 채팅 { $count }개 때문에 절전 모드로 전환되지 않음
    }

native-keep_awake_elsewhere = 다른 워크스페이스의 채팅 때문에 절전 모드로 전환되지 않음

native-keep_awake_on_battery = 채팅이 작업 중이지만 이 컴퓨터는 배터리로 작동 중이어서 절전 모드로 전환될 수 있습니다.

native-keep_awake_no_login_session = 여기서는 사용할 수 없습니다. Linux는 로그인 세션에서만 이 기능을 제공하며 Zuse는 세션 없이 실행 중입니다.

native-keep_awake_unsupported = 여기서는 사용할 수 없습니다. 이 컴퓨터의 시스템이 이 기능을 제공하지 않습니다.

native-keep_awake_this_computer = 이 컴퓨터를 절전 모드로 전환하지 않는 중

native-keep_awake_computer = { $computer } 컴퓨터를 절전 모드로 전환하지 않는 중

native-keep_awake_computers_plural =
    { $count ->
       *[other] 컴퓨터 { $count }대를 절전 모드로 전환하지 않는 중
    }

native-keep_awake_when = 절전 방지

native-keep_awake_when_detail = 채팅이 작업하는 동안 절전 모드로 전환되지 않습니다. 덮개를 닫으면 절전 모드로 전환됩니다.

native-keep_awake_also_on_battery = 배터리 사용 중에도

native-keep_awake_also_on_battery_detail = 전원이 없어도 절전 모드로 전환되지 않습니다. 배터리를 더 씁니다.

native-keep_awake_can_sleep = 이제 이 컴퓨터가 절전 모드로 전환될 수 있음

native-keep_awake_computer_can_sleep = 이제 { $computer } 컴퓨터가 절전 모드로 전환될 수 있음

# Context: Approval card, a short button next to "Allow once": allow it for the whole chat.
native-permission_this_chat = 이 채팅

# Context: Approval card, a short button next to "Allow once": allow it in the whole project from now on.
native-permission_always = 항상

# Context: Approval card, tooltip of the picker; quotes the two buttons.
native-permission_scope_tip = “이 채팅”과 “항상”이 허용하는 범위

# Context: Chat, an MCP server's view: button that agrees to what an MCP server's view asks.
native-mcp_app_allow = 허용

# Context: Chat, an MCP server's view: button that agrees, and to the same tool again while this view is open.
native-mcp_app_always = 여기서 항상 허용

# Context: Chat, an MCP server's view: button that refuses what an MCP server's view asks.
native-mcp_app_deny = 허용 안 함

# Context: Chat, an MCP server's view: question above the tool's arguments. $tool is the tool's name, $server the MCP server's.
native-mcp_app_run_tool = 이 보기가 { $server }에서 “{ $tool }”을(를) 실행하도록 허용할까요?

# Context: Chat, an MCP server's view: question above a web address.
native-mcp_app_open_link = 이 링크를 열까요?

# Context: Chat, an MCP server's view: question above the message. $server is the MCP server's name.
native-mcp_app_send_message = { $server }의 이 메시지를 채팅에 보낼까요?

# Context: Chat, an MCP server's view: question above a file name.
native-mcp_app_save_file = 이 파일을 저장할까요?

# Context: Chat, an MCP server's view: button.
native-mcp_app_full_screen = 전체 화면

# Context: Chat, an MCP server's view: button.
native-mcp_app_exit_full_screen = 전체 화면 종료

# Context: Chat, an MCP server's view: chip: the view can no longer reach its server.
native-mcp_app_ended = 연결 안 됨

# Context: Chat, an MCP server's view: tooltip of the chip.
native-mcp_app_ended_detail = 에이전트 세션이 종료되었습니다. 마지막 결과입니다.

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_loading = 보기를 불러오는 중…

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_waiting = 연결을 기다리는 중…

# Context: Chat, an MCP server's view: in place of the view, when the tool had no plain result.
native-mcp_app_failed = 이 보기를 표시할 수 없습니다.

# Context: Chat, an MCP server's view: above the tool's plain result.
native-mcp_app_failed_result = 이 보기를 표시할 수 없습니다. 도구의 결과를 보여 드립니다.

# Context: Chat, an MCP server's view: button that loads the view again.
native-mcp_app_retry = 다시 시도
# Context: Shown on an agent's question when its answer could not leave: the chat's computer is not connected. The answer is kept.
native-question_not_connected = 연결되어 있지 않아 답변을 보내지 못했습니다.

# Context: Prompt links. Notice: an opened prompt link carries no text.
native-prompt_link_no_prompt = 이 링크에는 프롬프트가 없습니다.

# Context: Prompt links. Notice: an opened prompt link's text is over the limit.
native-prompt_link_too_long = 링크의 프롬프트가 8,000자를 넘습니다.

# Context: Prompt links. Notice: every character of an opened prompt link was invisible.
native-prompt_link_only_hidden = 링크의 프롬프트에 보이는 텍스트가 없습니다.

# Context: Prompt links. Notice: an opened prompt link's repository isn't an address.
native-prompt_link_bad_repository = 링크의 저장소를 읽을 수 없습니다.

# Context: Prompt links. Notice: the new chat for a prompt link couldn't open.
native-prompt_link_no_chat = 링크의 새 채팅을 열지 못했습니다.

# Context: Prompt links. Button on a message you sent: copies a link that opens Zuse with this message written.
native-prompt_link_copy = 프롬프트 링크 복사

# Context: Prompt links. Notice after copying a prompt link.
native-prompt_link_copied = 프롬프트 링크를 복사했습니다

# Context: Prompt links. Notice after copying a prompt link of a message that also has attachments.
native-prompt_link_copied_text = 파일과 메모를 빼고 링크를 복사했습니다

# Context: Prompt links. Notice: the text can't be a prompt link.
native-prompt_link_copy_too_long = 8,000자를 넘어 링크로 만들 수 없습니다.

# Context: Prompt links. Notice: nothing visible to put in a prompt link.
native-prompt_link_copy_empty = 링크에 넣을 텍스트가 없습니다.

# Context: Prompt links. Dialog title: a prompt from a link, shown before it becomes a draft.
native-prompt_link_review_title = 먼저 이 프롬프트를 확인하세요

# Context: Prompt links. Dialog text under "Check this prompt first".
native-prompt_link_review_body = 링크에서 온 프롬프트입니다. 직접 보내기 전에는 아무것도 전송되지 않습니다.

# Context: Prompt links. Dialog title: a prompt link opened while the new chat already has a draft.
native-prompt_link_draft_title = 보내지 않은 초안이 있습니다

# Context: Prompt links. Dialog text under "You have an unsent draft".
native-prompt_link_draft_body = 이 링크의 프롬프트를 아래에 추가하거나 텍스트를 바꾸세요.

# Context: Prompt links. Dialog warning. $count (number): characters removed from the prompt.
native-prompt_link_hidden_plural =
    { $count ->
        [one] 보이지 않는 문자 1개를 제거했습니다.
       *[other] 보이지 않는 문자 { $count }개를 제거했습니다.
    }

# Context: Prompt links. Dialog warning: the prompt has long web addresses.
native-prompt_link_addresses = 메시지 입력란은 웹 주소를 줄여 보여 줍니다. 여기에는 전체가 표시됩니다.

# Context: Prompt links. Dialog button: put the prompt below the draft.
native-prompt_link_add = 초안에 추가

# Context: Prompt links. Dialog button: put the prompt in place of the draft's text.
native-prompt_link_replace = 텍스트 바꾸기

# Context: Prompt links. Dialog button: write the prompt into a new chat.
native-prompt_link_use = 프롬프트 사용

# Context: Prompt links. Notice. $name (text): the agent or model a prompt link asked for.
native-prompt_link_unavailable = { $name } 사용 불가, 기본값 사용

# Context: Settings, Voice: page subtitle.
native-dictation_about = 입력하는 대신 말하세요.

# Context: Settings, Voice: label of the choice of who turns speech into text.
native-dictation_listener = 텍스트 변환 방식

# Context: A choice under "Transcribe with": the speech recognition built into macOS.
native-dictation_system = Apple 음성 인식

# Context: Under "Apple speech recognition".
native-dictation_system_note = 오디오는 이 Mac을 벗어나지 않습니다.

# Context: A choice under "Transcribe with": Zuse’s own speech model.
native-dictation_local = 이 컴퓨터

# Context: Under "This computer".
native-dictation_local_note = 빠름, 14개 언어. 오디오는 이 컴퓨터를 벗어나지 않습니다.

# Context: A choice under "Transcribe with": a slower speech model that knows about 100 languages.
native-dictation_multilingual = 이 컴퓨터, 더 많은 언어

# Context: Under "This computer, more languages".
native-dictation_multilingual_note = 느림, 약 100개 언어. 오디오는 이 컴퓨터를 벗어나지 않습니다.

# Context: Under the choice "Codex".
native-dictation_codex_note = Codex 로그인으로 오디오를 OpenAI에 보냅니다.

# Context: Settings, Voice: Codex was chosen but nobody is signed in to it on this computer.
native-dictation_codex_missing = 사용하려면 에이전트에서 Codex에 로그인하세요.

# Context: Settings, Voice: row about the downloaded speech model.
native-dictation_model = 음성 모델

# Context: Settings, Voice: how large the downloaded speech model is.
native-dictation_model_size = 이 컴퓨터에서 { $size } 사용

# Context: Settings, Voice: the speech model has to be downloaded before dictating.
native-dictation_model_missing = 한 번만 필요합니다. 이후에는 오프라인으로 작동합니다.

# Context: Card above the microphone before the first dictation.
native-dictation_setup_title = 이 컴퓨터에서 받아쓰기

# Context: Card above the microphone before the first dictation.
native-dictation_setup_body = 한 번 내려받으면 오프라인으로 작동합니다. 말한 내용은 이 컴퓨터를 벗어나지 않습니다.

# Context: Button that downloads the speech model.
native-dictation_download = { $size } 다운로드

# Context: Button that lets macOS download its own speech model.
native-dictation_download_system = 다운로드

# Context: Button that opens the other ways to dictate in Settings.
native-dictation_other = 다른 옵션

# Context: While the speech model downloads.
native-dictation_downloading = 음성 모델 다운로드 중

# Context: While macOS downloads its own speech model and gives no size.
native-dictation_downloading_note = 몇 분 걸릴 수 있습니다.

# Context: How much of the speech model has arrived, such as "120 MB of 335 MB".
native-dictation_progress = { $received } / { $total }

# Context: The download arrived and its checksum is compared.
native-dictation_checking = 다운로드 확인 중…

# Context: Heading of the card above the microphone once the speech model is there.
native-dictation_ready_title = 받아쓰기 준비 완료

# Context: The speech model is ready and the card above the microphone is still open.
native-dictation_ready = 마이크를 누르고 말하세요.

# Context: The card above the microphone when the person had turned dictation off.
native-dictation_off = 받아쓰기가 꺼져 있습니다

# Context: Under "Dictation is off".
native-dictation_off_body = 켜면 입력하는 대신 말할 수 있습니다.

# Context: Button that turns dictation on again.
native-dictation_turn_on = 켜기

# Context: Heading of the card above the microphone when the speech model could not be downloaded.
native-dictation_failed_title = 다운로드가 완료되지 않았습니다

# Context: The speech model download failed.
native-dictation_problem_connection = 연결을 확인하고 다시 시도하세요.

# Context: The speech model download failed.
native-dictation_problem_disk = 디스크 공간이 부족합니다.

# Context: The speech model download failed its checksum.
native-dictation_problem_checksum = 파일이 손상되었습니다. 다시 다운로드하세요.

# Context: The speech model download failed.
native-dictation_problem_other = 음성 모델을 저장할 수 없습니다. 다시 시도하세요.

# Context: Heading of the card above the microphone on a computer that can't run the speech model.
native-dictation_none_title = Codex로 받아쓰기

# Context: Nothing on this computer can turn speech into text.
native-dictation_none = 이 컴퓨터에서는 음성 모델을 실행할 수 없습니다. 대신 에이전트에서 Codex에 로그인하세요.

# Context: Heading of the card above the microphone when this computer's Zuse is too old.
native-dictation_outdated_title = Zuse 업데이트가 필요합니다

# Context: The app is newer than the Zuse running on this computer.
native-dictation_outdated = 계정 없이 받아쓰려면 이 컴퓨터의 Zuse를 업데이트하세요.

# Context: Settings, Voice: how the microphone in the message box works.
native-dictation_how = 메시지 입력란의 마이크를 누르고 말하세요. 다시 누르면 텍스트가 추가됩니다. 말하는 동안 누르고 있어도 됩니다.

# Context: Settings, Voice: below the name of the dictation shortcut.
native-dictation_shortcut = 눌러서 시작하고 멈추거나, 말하는 동안 누르고 있으세요.

# Context: Settings, Voice: title above the person's own list of words.
native-dictation_words = 내 단어

# Context: Settings, Voice: what the list of words is for.
native-dictation_words_about = 받아쓰기에서 정확히 적어야 할 이름과 용어입니다. 발음이 같은 단어도 고칩니다.

# Context: Settings, Voice: placeholder for a new word. Tokio is a programming library; keep it.
native-dictation_word_write = 단어 추가(예: Tokio)

# Context: Settings, Voice: placeholder for what dictation writes instead of the word.
native-dictation_word_heard = 들리는 말(선택 사항)

# Context: Settings, Voice: label of the button that removes a word from the list.
native-dictation_word_remove = { $word } 제거

# Context: Stands in for the computer’s name, in the middle of a sentence.
native-dictation_your_computer = 내 컴퓨터

# Context: Web, Settings, Voice: where dictated audio goes.
native-dictation_web_note = 오디오는 { $computer }(으)로만 전송됩니다.

# Context: Web, Settings, Voice: under the choice named after the computer.
native-dictation_web_local_note = 빠름, 14개 언어. 오디오는 { $computer }(으)로만 전송됩니다.

# Context: Web: a slower speech model on the named computer.
native-dictation_web_multilingual = { $computer }, 더 많은 언어

# Context: Web, Settings, Voice: under the slower model.
native-dictation_web_multilingual_note = 느림, 약 100개 언어. 오디오는 { $computer }(으)로만 전송됩니다.

# Context: Web, Settings, Voice: under the choice "Codex".
native-dictation_web_codex_note = { $computer }에서 Codex 로그인으로 오디오를 OpenAI에 보냅니다.

# Context: Web: title of the card above the microphone before the first dictation.
native-dictation_web_setup_title = { $computer }(으)로 받아쓰기

# Context: Web: card above the microphone before the first dictation.
native-dictation_web_setup = 한 번 내려받으면 오프라인으로 작동합니다. 오디오는 { $computer }(으)로만 전송됩니다.

# Context: Web: the speech model is ready and the card above the microphone is still open.
native-dictation_web_ready = 마이크를 선택하고 말하세요.

# Context: Web: the browser app is newer than the Zuse on the computer.
native-dictation_web_outdated = 여기서 받아쓰려면 { $computer }의 Zuse를 업데이트하세요.

# Context: Web: nothing on the computer can turn speech into text.
native-dictation_web_none = { $computer }에서는 음성 모델을 실행할 수 없습니다. 그곳에서 Codex에 로그인하면 받아쓰기를 할 수 있습니다.

# Context: Web, Settings, Voice: how large the downloaded speech model is.
native-dictation_web_model_size = { $computer }에서 { $size } 사용

# Context: Web, Settings, Voice: how the microphone works.
native-dictation_web_how = 메시지 입력란의 마이크를 선택하고 말하세요. 다시 선택하면 텍스트가 메시지에 추가됩니다.

# Context: The microphone button at rest.
native-dictation_start = 받아쓰기

# Context: Web: the browser opens the microphone.
native-dictation_web_opening = 마이크 여는 중…

# Context: The microphone button while listening.
native-dictation_stop = 중지하고 텍스트 추가

# Context: Web: the microphone button while the computer transcribes.
native-dictation_web_cancel = 텍스트로 변환 중입니다. 취소하려면 선택하세요.

# Context: Web: the recording had no words.
native-dictation_web_no_speech = 들린 말이 없습니다.

# Context: Web: the person or browser refused the microphone.
native-dictation_web_denied = 브라우저에서 이 사이트의 마이크를 허용한 다음 다시 시도하세요.

# Context: Web: the device has no microphone.
native-dictation_web_no_microphone = 마이크를 찾을 수 없습니다.

# Context: Web: the microphone could not be opened.
native-dictation_web_microphone_failed = 마이크를 열지 못했습니다. 다시 시도하세요.

# Context: Web: the page was opened over plain HTTP.
native-dictation_web_insecure = 브라우저는 HTTPS 또는 해당 컴퓨터에서 직접 열었을 때만 마이크를 공유합니다.

# Context: Web: the transcription failed without a reason.
native-dictation_web_failed = 받아쓰기가 되지 않았습니다. 메시지는 그대로입니다.

# Context: Settings switch: underline misspelled words in the message composer.
native-spelling_check = 맞춤법 검사

# Context: Settings: what the spelling switch does on desktop.
native-spelling_check_detail = 메시지에서 철자가 틀린 영어 단어에 밑줄을 표시합니다. 마우스 오른쪽 버튼으로 클릭하면 추천 단어가 표시됩니다. 코드, 경로 및 명령은 제외됩니다.

# Context: Settings switch: fix typos while typing.
native-spelling_auto_correct = 자동 수정

# Context: Settings: what the auto-correct switch does on desktop.
native-spelling_auto_correct_detail = 단어 입력을 마치면 흔한 영어 오타를 수정합니다. 실행 취소하면 입력한 내용으로 돌아갑니다.

# Context: Settings: the person's own dictionary.
native-spelling_words = 추가한 단어

# Context: Settings: what being in the person's own dictionary means.
native-spelling_words_detail = 밑줄을 표시하거나 수정하지 않습니다.

# Context: Right-click menu of a misspelled word: accept it from now on.
native-spelling_add_word = 사전에 추가

# Context: Right-click menu of a misspelled word nothing is close to.
native-spelling_no_suggestions = 추천 단어 없음

# Context: Web settings: the browser itself checks the spelling.
native-spelling_check_web_detail = 브라우저가 메시지에서 철자가 틀린 단어에 밑줄을 표시하도록 합니다.

# Context: Web settings: the browser or touch keyboard itself corrects.
native-spelling_auto_correct_web_detail = 브라우저나 키보드가 메시지의 오타를 수정하도록 합니다.

# Context: Settings, before the dictionary is downloaded: what spelling does and that it needs a download, offered by the button beside it.
native-spelling_install_detail = 메시지에서 철자가 틀린 영어 단어에 밑줄을 표시하고 오타를 수정합니다. 사전이 필요합니다. 메시지는 이 컴퓨터에서 검사됩니다.

# Context: Settings: the spelling dictionary is being downloaded.
native-spelling_downloading = 사전 다운로드 중…

# Context: Settings: saving the downloaded spelling dictionary failed.
native-spelling_download_failed = 사전을 저장할 수 없습니다. 다시 시도하세요.

# Context: Settings: the downloaded dictionary, with a button to remove it.
native-spelling_dictionary = 영어 사전

# Context: Settings: the space the dictionary takes, such as 1 MB, and where checking happens.
native-spelling_dictionary_detail = { $size }를 사용합니다. 메시지는 이 컴퓨터에서 검사됩니다.
