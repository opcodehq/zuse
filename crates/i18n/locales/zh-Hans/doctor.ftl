# What `zuse doctor` reports about an installation. Keep commands, flags and product names as they are.

doctor-title_engine = 引擎
doctor-title_account = 账号
doctor-title_data_folder = 数据文件夹
doctor-title_disk_space = 磁盘空间
doctor-title_agents = 智能体
doctor-title_remote_access = 远程访问
doctor-title_service = 后台服务
doctor-version_current = { $version }，已是最新
doctor-version_available = { $version }。有新版本 { $latest }。
doctor-version_unchecked = { $version }。无法检查更新。
doctor-fix_download = 从 { $url } 下载。
doctor-fix_connection = 检查网络连接，然后重试。
doctor-engine_running = 正在运行，有响应
doctor-engine_older = 正在运行版本 { $version }，但此命令的版本是 { $installed }。
doctor-fix_restart = 退出 Zuse 并重新打开，以使用较新的版本。
doctor-fix_reopen = 退出 Zuse 并重新打开。
doctor-engine_silent = 正在运行，但在端口 { $port } 上没有响应。
doctor-fix_silent = 退出 Zuse 并重新打开。如果它使用其他端口，请用 `--ipc-port` 指定。
doctor-engine_stopped = 未运行
doctor-fix_open = 打开 Zuse，或运行 `zuse serve`。
# $port is a port number, never locale-formatted.
doctor-port_taken = 未运行，并且其他程序占用了端口 { $port }。
doctor-fix_port = 退出该程序，或用其他 `--ipc-port` 启动 Zuse。
doctor-account_in = 已登录
# An account is optional, so this is not a problem.
doctor-account_out = 未登录。没有账号也可以使用 Zuse。
doctor-account_damaged = 无法读取已保存的登录信息。
doctor-data_ready = 可以读写
doctor-data_missing = 尚不存在。Zuse 首次启动时会创建它。
doctor-data_denied = 当前用户无法读写。
doctor-fix_data = 授予你的用户访问该文件夹的权限，或用 `ZUSE_DATA_DIR` 选择其他文件夹。
doctor-disk_free = 剩余 { $free }
doctor-disk_unknown = 无法读取剩余空间。
doctor-fix_disk = 请释放一些空间。磁盘已满时 Zuse 无法保存聊天。
# $version is the version of a coding agent such as Codex.
doctor-agent_ready = { $version }，已登录
doctor-agent_off = 已在设置中关闭
doctor-agent_signed_out = { $version }，未登录
doctor-agent_broken = 已安装，但无法启动或未提供版本。
doctor-fix_agent_broken = 请重新安装。
doctor-fix_sign_in = 在设置的“本地智能体”中登录。
# $names lists coding agents that this computer does not have.
doctor-agents_absent = 未安装：{ $names }
doctor-agents_none = 未安装任何编程智能体。
doctor-fix_agents = 在设置的“本地智能体”中安装。
# $command is a command to type in a terminal. Keep the backquotes.
doctor-fix_run = 运行 `{ $command }`。
doctor-tool_missing = 未安装，或无法启动。
doctor-fix_install = 从 { $url } 安装。
doctor-remote_off = 关闭。只有这台电脑可以使用。
# $ways lists networks such as Local network and Tailscale. $count is the number of paired devices.
doctor-remote_on = 开启：{ $ways }。已配对设备：{ $count }
doctor-remote_account = Zuse 账号
doctor-remote_waiting = 只有 Zuse 运行时其他设备才能连接。
doctor-remote_failed = 已开启，但其他设备无法访问这台电脑。
doctor-fix_remote = 在设置的“远程访问”中关闭后重新开启。
doctor-remote_unknown = Zuse 未提供其他设备的连接方式。
doctor-service_none = 未安装。应用或 `zuse serve` 打开时 Zuse 才会运行。
doctor-service_running = 正在运行
# The desktop app and the background service cannot run at the same time.
doctor-service_taken = 已安装，但因 Zuse 已打开而未运行。
doctor-service_stopped = 已安装，但未运行。
doctor-service_failed = 已安装，但因错误而停止。
doctor-service_unknown = 系统未提供它是否在运行。
doctor-wsl_none = 未安装。只有 Linux 中的项目才需要它。
doctor-wsl_ready = Linux 发行版：{ $count }
doctor-wsl_silent = 已安装，但没有响应。
doctor-timeout = 响应时间过长。
doctor-fix_timeout = 等电脑不太繁忙时再次运行 `zuse doctor`。
doctor-summary_fine = 未发现问题。
# The last line of zuse doctor.
doctor-summary_problems = 问题：{ $problems }。警告：{ $warnings }。
