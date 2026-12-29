# Settings, Diagnostics: what Zuse runs on a computer and what went wrong.

diagnostics-title = 诊断
diagnostics-description = Zuse 正在运行什么，以及出了什么问题。
diagnostics-cpu = 处理器
diagnostics-memory = 内存
# After a percentage in large type: 49% of 12 cores.
diagnostics-of_cores =
    { $count ->
        [one] / 1 核
       *[other] / { $count } 核
    }
# After a size in large type: 3.1 GB of 34.4 GB.
diagnostics-of_memory = / { $total }
diagnostics-running = 正在运行
diagnostics-idle = 没有正在运行的智能体、终端或开发服务器。
diagnostics-kind_zuse = 应用及其辅助程序
diagnostics-kind_agent = 智能体
diagnostics-kind_mcp_server = MCP 服务器
# A command that a coding agent runs, such as a build.
diagnostics-kind_tool = 命令
diagnostics-kind_terminal = 终端
diagnostics-kind_dev_server = 开发服务器
diagnostics-kind_other = 程序
diagnostics-untitled = 无标题聊天
diagnostics-stop = 停止
diagnostics-stopping = 正在停止…
# $name is what runs, such as Codex or zsh.
diagnostics-confirm = 停止 { $name }？
diagnostics-confirm_run = 这会结束智能体在此聊天中的运行。发送消息即可重新开始。
diagnostics-confirm_program = 这会关闭终端并结束其中运行的程序。
diagnostics-errors = 最近的错误
diagnostics-checks = 检查
# $count is how many checks found nothing wrong.
diagnostics-checks_fine = { $count } 项检查通过
diagnostics-check_again = 重新检查
diagnostics-checking = 正在检查…
diagnostics-copy = 复制报告
diagnostics-copied = 已复制报告
diagnostics-measuring = 正在测量…
diagnostics-offline = 这台电脑未连接。
diagnostics-outdated = 请更新这台电脑上的 Zuse，以查看它运行的内容。
