# Settings, Diagnostics: what Zuse runs on a computer and what went wrong.

diagnostics-title = Diagnostics
diagnostics-description = What Zuse is running, and what went wrong.
diagnostics-cpu = Processor
diagnostics-memory = Memory
# After a percentage in large type: 49% of 12 cores.
diagnostics-of_cores =
    { $count ->
        [one] of 1 core
       *[other] of { $count } cores
    }
# After a size in large type: 3.1 GB of 34.4 GB.
diagnostics-of_memory = of { $total }
diagnostics-running = Running now
diagnostics-idle = No agents, terminals or dev servers are running.
diagnostics-kind_zuse = The app and its helpers
diagnostics-kind_agent = Agent
diagnostics-kind_mcp_server = MCP server
# A command that a coding agent runs, such as a build.
diagnostics-kind_tool = Command
diagnostics-kind_terminal = Terminal
diagnostics-kind_dev_server = Dev server
diagnostics-kind_other = Program
diagnostics-untitled = Untitled chat
diagnostics-stop = Stop
diagnostics-stopping = Stopping…
# $name is what runs, such as Codex or zsh.
diagnostics-confirm = Stop { $name }?
diagnostics-confirm_run = This ends the agent's run in this chat. Send a message to start it again.
diagnostics-confirm_program = This closes the terminal and ends the program that runs in it.
diagnostics-errors = Recent errors
diagnostics-checks = Checks
# $count is how many checks found nothing wrong.
diagnostics-checks_fine =
    { $count ->
        [one] 1 check passed
       *[other] { $count } checks passed
    }
diagnostics-check_again = Check again
diagnostics-checking = Checking…
diagnostics-copy = Copy report
diagnostics-copied = Report copied
diagnostics-measuring = Measuring…
diagnostics-offline = This computer isn't connected.
diagnostics-outdated = Update Zuse on this computer to see what it runs.
