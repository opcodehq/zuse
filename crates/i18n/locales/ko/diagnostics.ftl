# Settings, Diagnostics: what Zuse runs on a computer and what went wrong.

diagnostics-title = 진단
diagnostics-description = Zuse가 실행 중인 항목과 문제가 생긴 항목입니다.
diagnostics-cpu = 프로세서
diagnostics-memory = 메모리
# After a percentage in large type: 49% of 12 cores.
diagnostics-of_cores =
    { $count ->
        [one] / 1코어
       *[other] / { $count }코어
    }
# After a size in large type: 3.1 GB of 34.4 GB.
diagnostics-of_memory = / { $total }
diagnostics-running = 실행 중
diagnostics-idle = 실행 중인 에이전트, 터미널 또는 개발 서버가 없습니다.
diagnostics-kind_zuse = 앱과 보조 프로그램
diagnostics-kind_agent = 에이전트
diagnostics-kind_mcp_server = MCP 서버
# A command that a coding agent runs, such as a build.
diagnostics-kind_tool = 명령
diagnostics-kind_terminal = 터미널
diagnostics-kind_dev_server = 개발 서버
diagnostics-kind_other = 프로그램
diagnostics-untitled = 제목 없는 채팅
diagnostics-stop = 중지
diagnostics-stopping = 중지하는 중…
# $name is what runs, such as Codex or zsh.
diagnostics-confirm = { $name }을(를) 중지할까요?
diagnostics-confirm_run = 이 채팅에서 에이전트의 실행이 끝납니다. 다시 시작하려면 메시지를 보내세요.
diagnostics-confirm_program = 터미널을 닫고 그 안에서 실행 중인 프로그램을 종료합니다.
diagnostics-errors = 최근 오류
diagnostics-checks = 검사
# $count is how many checks found nothing wrong.
diagnostics-checks_fine = 검사 { $count }개 통과
diagnostics-check_again = 다시 검사
diagnostics-checking = 검사하는 중…
diagnostics-copy = 보고서 복사
diagnostics-copied = 보고서를 복사했습니다
diagnostics-measuring = 측정하는 중…
diagnostics-offline = 이 컴퓨터는 연결되어 있지 않습니다.
diagnostics-outdated = 실행 중인 항목을 보려면 이 컴퓨터의 Zuse를 업데이트하세요.
