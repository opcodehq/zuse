# What `zuse doctor` reports about an installation. Keep commands, flags and product names as they are.

doctor-title_engine = 引擎
doctor-title_account = 帳號
doctor-title_data_folder = 資料目錄
doctor-title_disk_space = 磁碟空間
doctor-title_agents = 代理程式
doctor-title_remote_access = 遠端存取
doctor-title_service = 背景服務
doctor-version_current = { $version }，已是最新
doctor-version_available = { $version }。有新版本 { $latest }。
doctor-version_unchecked = { $version }。無法檢查更新。
doctor-fix_download = 從 { $url } 下載。
doctor-fix_connection = 檢查網路連線，然後重試。
doctor-engine_running = 執行中，有回應
doctor-engine_older = 執行中的版本是 { $version }，但此指令的版本是 { $installed }。
doctor-fix_restart = 結束 Zuse 並重新開啟，以使用較新的版本。
doctor-fix_reopen = 結束 Zuse 並重新開啟。
doctor-engine_silent = 執行中，但在連接埠 { $port } 上沒有回應。
doctor-fix_silent = 結束 Zuse 並重新開啟。如果它使用其他連接埠，請用 `--ipc-port` 指定。
doctor-engine_stopped = 未執行
doctor-fix_open = 開啟 Zuse，或執行 `zuse serve`。
# $port is a port number, never locale-formatted.
doctor-port_taken = 未執行，而且其他程式佔用了連接埠 { $port }。
doctor-fix_port = 結束該程式，或用其他 `--ipc-port` 啟動 Zuse。
doctor-account_in = 已登入
# An account is optional, so this is not a problem.
doctor-account_out = 未登入。沒有帳號也可以使用 Zuse。
doctor-account_damaged = 無法讀取已儲存的登入資訊。
doctor-data_ready = 可以讀寫
doctor-data_missing = 尚不存在。Zuse 首次啟動時會建立它。
doctor-data_denied = 目前的使用者無法讀寫。
doctor-fix_data = 授予你的使用者存取該資料夾的權限，或用 `ZUSE_DATA_DIR` 選擇其他資料夾。
doctor-disk_free = 剩餘 { $free }
doctor-disk_unknown = 無法讀取剩餘空間。
doctor-fix_disk = 請釋放一些空間。磁碟已滿時 Zuse 無法儲存聊天。
# $version is the version of a coding agent such as Codex.
doctor-agent_ready = { $version }，已登入
doctor-agent_off = 已在設定中關閉
doctor-agent_signed_out = { $version }，未登入
doctor-agent_broken = 已安裝，但無法啟動或未提供版本。
doctor-fix_agent_broken = 請重新安裝。
doctor-fix_sign_in = 在設定的「本機代理程式」中登入。
# $names lists coding agents that this computer does not have.
doctor-agents_absent = 未安裝：{ $names }
doctor-agents_none = 未安裝任何程式設計代理程式。
doctor-fix_agents = 在設定的「本機代理程式」中安裝。
# $command is a command to type in a terminal. Keep the backquotes.
doctor-fix_run = 執行 `{ $command }`。
doctor-tool_missing = 未安裝，或無法啟動。
doctor-fix_install = 從 { $url } 安裝。
doctor-remote_off = 關閉。只有這台電腦可以使用。
# $ways lists networks such as Local network and Tailscale. $count is the number of paired devices.
doctor-remote_on = 開啟：{ $ways }。已配對裝置：{ $count }
doctor-remote_account = Zuse 帳號
doctor-remote_waiting = 只有 Zuse 執行時其他裝置才能連線。
doctor-remote_failed = 已開啟，但其他裝置無法連到這台電腦。
doctor-fix_remote = 在設定的「遠端存取」中關閉後重新開啟。
doctor-remote_unknown = Zuse 未提供其他裝置的連線方式。
doctor-service_none = 未安裝。App 或 `zuse serve` 開啟時 Zuse 才會執行。
doctor-service_running = 執行中
# The desktop app and the background service cannot run at the same time.
doctor-service_taken = 已安裝，但因 Zuse 已開啟而未執行。
doctor-service_stopped = 已安裝，但未執行。
doctor-service_failed = 已安裝，但因錯誤而停止。
doctor-service_unknown = 系統未提供它是否在執行。
doctor-wsl_none = 未安裝。只有 Linux 中的專案才需要它。
doctor-wsl_ready = Linux 發行版：{ $count }
doctor-wsl_silent = 已安裝，但沒有回應。
doctor-timeout = 回應時間過長。
doctor-fix_timeout = 等電腦不太忙碌時再次執行 `zuse doctor`。
doctor-summary_fine = 未發現問題。
# The last line of zuse doctor.
doctor-summary_problems = 問題：{ $problems }。警告：{ $warnings }。
