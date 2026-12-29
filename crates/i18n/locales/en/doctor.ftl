# What `zuse doctor` reports about an installation. Keep commands, flags and product names as they are.

doctor-title_engine = Engine
doctor-title_account = Account
doctor-title_data_folder = Data folder
doctor-title_disk_space = Disk space
doctor-title_agents = Agents
doctor-title_remote_access = Remote access
doctor-title_service = Background service
doctor-version_current = { $version }, up to date
doctor-version_available = { $version }. Version { $latest } is available.
doctor-version_unchecked = { $version }. Couldn't check for updates.
doctor-fix_download = Download it from { $url }.
doctor-fix_connection = Check the internet connection, then try again.
doctor-engine_running = Running and answering
doctor-engine_older = Running version { $version }, but this command is { $installed }.
doctor-fix_restart = Quit Zuse and open it again to use the newer version.
doctor-fix_reopen = Quit Zuse and open it again.
doctor-engine_silent = Running, but it doesn't answer on port { $port }.
doctor-fix_silent = Quit Zuse and open it again. If it uses another port, pass it with `--ipc-port`.
doctor-engine_stopped = Not running
doctor-fix_open = Open Zuse, or run `zuse serve`.
# $port is a port number, never locale-formatted.
doctor-port_taken = Not running, and another program uses port { $port }.
doctor-fix_port = Quit that program, or start Zuse with another `--ipc-port`.
doctor-account_in = Signed in
# An account is optional, so this is not a problem.
doctor-account_out = Not signed in. Zuse works without an account.
doctor-account_damaged = The saved sign-in can't be read.
doctor-data_ready = Can be read and written
doctor-data_missing = Doesn't exist yet. Zuse makes it when it first starts.
doctor-data_denied = This user can't read and write it.
doctor-fix_data = Give your user access to the folder, or choose another one with `ZUSE_DATA_DIR`.
doctor-disk_free = { $free } free
doctor-disk_unknown = The free space can't be read.
doctor-fix_disk = Free up some space. Zuse can't save chats on a full disk.
# $version is the version of a coding agent such as Codex.
doctor-agent_ready = { $version }, signed in
doctor-agent_off = Turned off in Settings
doctor-agent_signed_out = { $version }, not signed in
doctor-agent_broken = Installed, but it didn't start or say its version.
doctor-fix_agent_broken = Install it again.
doctor-fix_sign_in = Sign in from Settings, under Local agents.
# $names lists coding agents that this computer does not have.
doctor-agents_absent = Not installed: { $names }
doctor-agents_none = No coding agent is installed.
doctor-fix_agents = Install one from Settings, under Local agents.
# $command is a command to type in a terminal. Keep the backquotes.
doctor-fix_run = Run `{ $command }`.
doctor-tool_missing = Not installed, or it doesn't start.
doctor-fix_install = Install it from { $url }.
doctor-remote_off = Off. Only this computer can use it.
# $ways lists networks such as Local network and Tailscale. $count is the number of paired devices.
doctor-remote_on = On: { $ways }. Paired devices: { $count }
doctor-remote_account = Zuse account
doctor-remote_waiting = Other devices can only connect while Zuse is running.
doctor-remote_failed = Turned on, but other devices can't reach this computer.
doctor-fix_remote = Turn it off and on again in Settings, under Remote access.
doctor-remote_unknown = Zuse didn't say how other devices connect.
doctor-service_none = Not installed. Zuse runs while the app or `zuse serve` is open.
doctor-service_running = Running
# The desktop app and the background service cannot run at the same time.
doctor-service_taken = Installed, but not running, because Zuse is already open.
doctor-service_stopped = Installed, but not running.
doctor-service_failed = Installed, but it stopped with an error.
doctor-service_unknown = The system didn't say whether it runs.
doctor-wsl_none = Not installed. You only need it for projects inside Linux.
doctor-wsl_ready = Linux distributions: { $count }
doctor-wsl_silent = Installed, but it doesn't answer.
doctor-timeout = Took too long to answer.
doctor-fix_timeout = Run `zuse doctor` again when the computer is less busy.
doctor-summary_fine = No problems found.
# The last line of zuse doctor.
doctor-summary_problems = Problems: { $problems }. Warnings: { $warnings }.
