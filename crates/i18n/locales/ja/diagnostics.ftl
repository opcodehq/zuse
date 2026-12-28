# Settings, Diagnostics: what Zuse runs on a computer and what went wrong.

diagnostics-title = 診断
diagnostics-description = このコンピューターで Zuse が実行しているものと、最近のエラーを確認できます。
diagnostics-cpu = プロセッサー
diagnostics-memory = メモリ
# After a percentage in large type: 49% of 12 cores.
diagnostics-of_cores =
    { $count ->
        [one] / 1 コア
       *[other] / { $count } コア
    }
# After a size in large type: 3.1 GB of 34.4 GB.
diagnostics-of_memory = / { $total }
# $peak is a size or a percentage.
diagnostics-peak = 過去 5 分間の最大: { $peak }
diagnostics-running = 実行中
diagnostics-running_detail = このページを開いている間だけ測定します。グラフは最大で過去 5 分間を示します。
diagnostics-idle = 実行中のエージェント、ターミナル、開発サーバーはありません。
diagnostics-kind_zuse = アプリと補助プログラム
diagnostics-kind_agent = エージェント
diagnostics-kind_mcp_server = MCP サーバー
# A command that a coding agent runs, such as a build.
diagnostics-kind_tool = コマンド
diagnostics-kind_terminal = ターミナル
diagnostics-kind_dev_server = 開発サーバー
diagnostics-kind_other = プログラム
diagnostics-untitled = 無題のチャット
diagnostics-stop = 停止
diagnostics-stopping = 停止中…
# $name is what runs, such as Codex or zsh.
diagnostics-confirm = { $name } を停止しますか？
diagnostics-confirm_run = このチャットでのエージェントの実行が終了します。再開するにはメッセージを送信してください。
diagnostics-confirm_program = ターミナルを閉じ、その中で実行中のプログラムを終了します。
diagnostics-errors = 最近のエラー
diagnostics-errors_detail = 過去 24 時間に失敗した実行です。
diagnostics-errors_none = エラーはありません。
diagnostics-checks = チェック
# Keep zuse doctor as it is: it is a command.
diagnostics-checks_detail = zuse doctor と同じチェックです。
# $count is how many checks found nothing wrong.
diagnostics-checks_fine = { $count } 件のチェックは問題なし
diagnostics-check_again = 再チェック
diagnostics-checking = チェック中…
diagnostics-copy = レポートをコピー
diagnostics-copied = レポートをコピーしました
diagnostics-measuring = 測定中…
diagnostics-offline = このコンピューターは接続されていません。
diagnostics-outdated = 実行中のものを見るには、このコンピューターの Zuse をアップデートしてください。
