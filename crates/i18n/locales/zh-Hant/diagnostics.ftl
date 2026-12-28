# Settings, Diagnostics: what Zuse runs on a computer and what went wrong.

diagnostics-title = 診斷
diagnostics-description = 查看 Zuse 正在這台電腦上執行什麼，以及最近出了什麼問題。
diagnostics-cpu = 處理器
diagnostics-memory = 記憶體
# After a percentage in large type: 49% of 12 cores.
diagnostics-of_cores =
    { $count ->
        [one] / 1 核心
       *[other] / { $count } 核心
    }
# After a size in large type: 3.1 GB of 34.4 GB.
diagnostics-of_memory = / { $total }
# $peak is a size or a percentage.
diagnostics-peak = 最近 5 分鐘最高：{ $peak }
diagnostics-running = 執行中
diagnostics-running_detail = 僅在此頁面開啟時測量。圖表最多顯示最近 5 分鐘。
diagnostics-idle = 沒有執行中的代理程式、終端機或開發伺服器。
diagnostics-kind_zuse = 應用程式及其輔助程式
diagnostics-kind_agent = 代理程式
diagnostics-kind_mcp_server = MCP 伺服器
# A command that a coding agent runs, such as a build.
diagnostics-kind_tool = 指令
diagnostics-kind_terminal = 終端機
diagnostics-kind_dev_server = 開發伺服器
diagnostics-kind_other = 程式
diagnostics-untitled = 未命名的聊天
diagnostics-stop = 停止
diagnostics-stopping = 正在停止…
# $name is what runs, such as Codex or zsh.
diagnostics-confirm = 停止 { $name }？
diagnostics-confirm_run = 這會結束代理程式在此聊天中的執行。傳送訊息即可重新開始。
diagnostics-confirm_program = 這會關閉終端機並結束其中執行的程式。
diagnostics-errors = 最近的錯誤
diagnostics-errors_detail = 最近 24 小時內失敗的執行。
diagnostics-errors_none = 沒有錯誤。
diagnostics-checks = 檢查
# Keep zuse doctor as it is: it is a command.
diagnostics-checks_detail = 與 zuse doctor 相同的檢查。
# $count is how many checks found nothing wrong.
diagnostics-checks_fine = { $count } 項檢查通過
diagnostics-check_again = 重新檢查
diagnostics-checking = 正在檢查…
diagnostics-copy = 複製報告
diagnostics-copied = 已複製報告
diagnostics-measuring = 正在測量…
diagnostics-offline = 這台電腦未連線。
diagnostics-outdated = 請更新這台電腦上的 Zuse，以查看它執行的內容。
