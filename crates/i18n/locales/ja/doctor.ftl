# What `zuse doctor` reports about an installation. Keep commands, flags and product names as they are.

doctor-title_engine = エンジン
doctor-title_account = アカウント
doctor-title_data_folder = データフォルダー
doctor-title_disk_space = ディスク容量
doctor-title_agents = エージェント
doctor-title_remote_access = リモートアクセス
doctor-title_service = バックグラウンドサービス
doctor-version_current = { $version }、最新です
doctor-version_available = { $version }。バージョン { $latest } を利用できます。
doctor-version_unchecked = { $version }。アップデートを確認できませんでした。
doctor-fix_download = { $url } からダウンロードしてください。
doctor-fix_connection = インターネット接続を確認して、もう一度お試しください。
doctor-engine_running = 実行中で、応答しています
doctor-engine_older = バージョン { $version } が実行中ですが、このコマンドは { $installed } です。
doctor-fix_restart = Zuse を終了して開き直すと、新しいバージョンになります。
doctor-fix_reopen = Zuse を終了して開き直してください。
doctor-engine_silent = 実行中ですが、ポート { $port } で応答しません。
doctor-fix_silent = Zuse を終了して開き直してください。別のポートを使っている場合は `--ipc-port` で指定してください。
doctor-engine_stopped = 実行されていません
doctor-fix_open = Zuse を開くか、`zuse serve` を実行してください。
# $port is a port number, never locale-formatted.
doctor-port_taken = 実行されておらず、別のプログラムがポート { $port } を使っています。
doctor-fix_port = そのプログラムを終了するか、別の `--ipc-port` で Zuse を起動してください。
doctor-account_in = サインイン済み
# An account is optional, so this is not a problem.
doctor-account_out = サインインしていません。Zuse はアカウントなしでも使えます。
doctor-account_damaged = 保存されたサインイン情報を読み取れません。
doctor-data_ready = 読み書きできます
doctor-data_missing = まだありません。Zuse の初回起動時に作成されます。
doctor-data_denied = このユーザーは読み書きできません。
doctor-fix_data = フォルダーへのアクセス権をユーザーに与えるか、`ZUSE_DATA_DIR` で別のフォルダーを選んでください。
doctor-disk_free = 空き { $free }
doctor-disk_unknown = 空き容量を読み取れません。
doctor-fix_disk = 空き容量を増やしてください。ディスクがいっぱいだとチャットを保存できません。
# $version is the version of a coding agent such as Codex.
doctor-agent_ready = { $version }、サインイン済み
doctor-agent_off = 設定でオフになっています
doctor-agent_signed_out = { $version }、サインインしていません
doctor-agent_broken = インストール済みですが、起動しないか、バージョンを返しませんでした。
doctor-fix_agent_broken = もう一度インストールしてください。
doctor-fix_sign_in = 設定の「ローカルエージェント」でサインインしてください。
# $names lists coding agents that this computer does not have.
doctor-agents_absent = 未インストール: { $names }
doctor-agents_none = コーディングエージェントがインストールされていません。
doctor-fix_agents = 設定の「ローカルエージェント」からインストールしてください。
# $command is a command to type in a terminal. Keep the backquotes.
doctor-fix_run = `{ $command }` を実行してください。
doctor-tool_missing = インストールされていないか、起動しません。
doctor-fix_install = { $url } からインストールしてください。
doctor-remote_off = オフ。このコンピューターだけで使えます。
# $ways lists networks such as Local network and Tailscale. $count is the number of paired devices.
doctor-remote_on = オン: { $ways }。ペアリング済みのデバイス: { $count }
doctor-remote_account = Zuse アカウント
doctor-remote_waiting = ほかのデバイスは Zuse の実行中だけ接続できます。
doctor-remote_failed = オンですが、ほかのデバイスからこのコンピューターに接続できません。
doctor-fix_remote = 設定の「リモートアクセス」でオフにしてから、もう一度オンにしてください。
doctor-remote_unknown = ほかのデバイスの接続方法を Zuse から取得できませんでした。
doctor-service_none = 未インストール。アプリか `zuse serve` を開いている間だけ Zuse が動作します。
doctor-service_running = 実行中
# The desktop app and the background service cannot run at the same time.
doctor-service_taken = インストール済みですが、Zuse がすでに開いているため実行されていません。
doctor-service_stopped = インストール済みですが、実行されていません。
doctor-service_failed = インストール済みですが、エラーで停止しました。
doctor-service_unknown = 実行中かどうかをシステムから取得できませんでした。
doctor-wsl_none = 未インストール。Linux 内のプロジェクトにだけ必要です。
doctor-wsl_ready = Linux ディストリビューション: { $count }
doctor-wsl_silent = インストール済みですが、応答しません。
doctor-timeout = 応答に時間がかかりすぎました。
doctor-fix_timeout = コンピューターの負荷が下がってから、もう一度 `zuse doctor` を実行してください。
doctor-summary_fine = 問題は見つかりませんでした。
# The last line of zuse doctor.
doctor-summary_problems = 問題: { $problems }。警告: { $warnings }。
