# What `zuse doctor` reports about an installation. Keep commands, flags and product names as they are.

doctor-title_engine = 엔진
doctor-title_account = 계정
doctor-title_data_folder = 데이터 폴더
doctor-title_disk_space = 디스크 공간
doctor-title_agents = 에이전트
doctor-title_remote_access = 원격 액세스
doctor-title_service = 백그라운드 서비스
doctor-version_current = { $version }, 최신 버전
doctor-version_available = { $version }. { $latest } 버전을 사용할 수 있습니다.
doctor-version_unchecked = { $version }. 업데이트를 확인하지 못했습니다.
doctor-fix_download = { $url }에서 다운로드하세요.
doctor-fix_connection = 인터넷 연결을 확인한 후 다시 시도하세요.
doctor-engine_running = 실행 중이며 응답합니다
doctor-engine_older = { $version } 버전이 실행 중이지만 이 명령은 { $installed }입니다.
doctor-fix_restart = Zuse를 종료했다가 다시 열어 새 버전을 사용하세요.
doctor-fix_reopen = Zuse를 종료했다가 다시 여세요.
doctor-engine_silent = 실행 중이지만 포트 { $port }에서 응답하지 않습니다.
doctor-fix_silent = Zuse를 종료했다가 다시 여세요. 다른 포트를 사용한다면 `--ipc-port`로 지정하세요.
doctor-engine_stopped = 실행 중이 아님
doctor-fix_open = Zuse를 열거나 `zuse serve`를 실행하세요.
# $port is a port number, never locale-formatted.
doctor-port_taken = 실행 중이 아니며 다른 프로그램이 포트 { $port }을(를) 사용합니다.
doctor-fix_port = 해당 프로그램을 종료하거나 다른 `--ipc-port`로 Zuse를 시작하세요.
doctor-account_in = 로그인됨
# An account is optional, so this is not a problem.
doctor-account_out = 로그인하지 않았습니다. Zuse는 계정 없이도 작동합니다.
doctor-account_damaged = 저장된 로그인 정보를 읽을 수 없습니다.
doctor-data_ready = 읽고 쓸 수 있음
doctor-data_missing = 아직 없습니다. Zuse가 처음 시작할 때 만듭니다.
doctor-data_denied = 이 사용자는 읽고 쓸 수 없습니다.
doctor-fix_data = 사용자에게 폴더 접근 권한을 주거나 `ZUSE_DATA_DIR`로 다른 폴더를 선택하세요.
doctor-disk_free = { $free } 남음
doctor-disk_unknown = 남은 공간을 읽을 수 없습니다.
doctor-fix_disk = 공간을 확보하세요. 디스크가 가득 차면 Zuse가 채팅을 저장할 수 없습니다.
# $version is the version of a coding agent such as Codex.
doctor-agent_ready = { $version }, 로그인됨
doctor-agent_off = 설정에서 꺼짐
doctor-agent_signed_out = { $version }, 로그인하지 않음
doctor-agent_broken = 설치되었지만 시작되지 않거나 버전을 알려 주지 않았습니다.
doctor-fix_agent_broken = 다시 설치하세요.
doctor-fix_sign_in = 설정의 로컬 에이전트에서 로그인하세요.
# $names lists coding agents that this computer does not have.
doctor-agents_absent = 설치되지 않음: { $names }
doctor-agents_none = 설치된 코딩 에이전트가 없습니다.
doctor-fix_agents = 설정의 로컬 에이전트에서 설치하세요.
# $command is a command to type in a terminal. Keep the backquotes.
doctor-fix_run = `{ $command }`을(를) 실행하세요.
doctor-tool_missing = 설치되지 않았거나 시작되지 않습니다.
doctor-fix_install = { $url }에서 설치하세요.
doctor-remote_off = 꺼짐. 이 컴퓨터에서만 사용할 수 있습니다.
# $ways lists networks such as Local network and Tailscale. $count is the number of paired devices.
doctor-remote_on = 켜짐: { $ways }. 페어링된 기기: { $count }
doctor-remote_account = Zuse 계정
doctor-remote_waiting = 다른 기기는 Zuse가 실행 중일 때만 연결할 수 있습니다.
doctor-remote_failed = 켜져 있지만 다른 기기가 이 컴퓨터에 연결할 수 없습니다.
doctor-fix_remote = 설정의 원격 액세스에서 껐다가 다시 켜세요.
doctor-remote_unknown = 다른 기기의 연결 방법을 Zuse에서 가져오지 못했습니다.
doctor-service_none = 설치되지 않음. 앱이나 `zuse serve`가 열려 있는 동안 Zuse가 실행됩니다.
doctor-service_running = 실행 중
# The desktop app and the background service cannot run at the same time.
doctor-service_taken = 설치되었지만 Zuse가 이미 열려 있어 실행 중이 아닙니다.
doctor-service_stopped = 설치되었지만 실행 중이 아닙니다.
doctor-service_failed = 설치되었지만 오류로 중지되었습니다.
doctor-service_unknown = 실행 중인지 시스템에서 확인하지 못했습니다.
doctor-wsl_none = 설치되지 않음. Linux 안의 프로젝트에만 필요합니다.
doctor-wsl_ready = Linux 배포판: { $count }
doctor-wsl_silent = 설치되었지만 응답하지 않습니다.
doctor-timeout = 응답이 너무 오래 걸렸습니다.
doctor-fix_timeout = 컴퓨터가 덜 바쁠 때 `zuse doctor`를 다시 실행하세요.
doctor-summary_fine = 문제를 찾지 못했습니다.
# The last line of zuse doctor.
doctor-summary_problems = 문제: { $problems }. 경고: { $warnings }.
