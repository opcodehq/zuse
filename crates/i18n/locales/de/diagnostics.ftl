# Settings, Diagnostics: what Zuse runs on a computer and what went wrong.

diagnostics-title = Diagnose
diagnostics-description = Was Zuse gerade ausführt und was schiefging.
diagnostics-cpu = Prozessor
diagnostics-memory = Arbeitsspeicher
# After a percentage in large type: 49% of 12 cores.
diagnostics-of_cores =
    { $count ->
        [one] von 1 Kern
       *[other] von { $count } Kernen
    }
# After a size in large type: 3.1 GB of 34.4 GB.
diagnostics-of_memory = von { $total }
diagnostics-running = Läuft gerade
diagnostics-idle = Es laufen keine Agenten, Terminals oder Entwicklungsserver.
diagnostics-kind_zuse = Die App und ihre Hilfsprogramme
diagnostics-kind_agent = Agent
diagnostics-kind_mcp_server = MCP-Server
# A command that a coding agent runs, such as a build.
diagnostics-kind_tool = Befehl
diagnostics-kind_terminal = Terminal
diagnostics-kind_dev_server = Entwicklungsserver
diagnostics-kind_other = Programm
diagnostics-untitled = Chat ohne Titel
diagnostics-stop = Beenden
diagnostics-stopping = Wird beendet…
# $name is what runs, such as Codex or zsh.
diagnostics-confirm = { $name } beenden?
diagnostics-confirm_run = Damit endet der Lauf des Agenten in diesem Chat. Sende eine Nachricht, um ihn neu zu starten.
diagnostics-confirm_program = Damit wird das Terminal geschlossen und das darin laufende Programm beendet.
diagnostics-errors = Letzte Fehler
diagnostics-checks = Prüfungen
# $count is how many checks found nothing wrong.
diagnostics-checks_fine =
    { $count ->
        [one] 1 Prüfung bestanden
       *[other] { $count } Prüfungen bestanden
    }
diagnostics-check_again = Erneut prüfen
diagnostics-checking = Wird geprüft…
diagnostics-copy = Bericht kopieren
diagnostics-copied = Bericht kopiert
diagnostics-measuring = Wird gemessen…
diagnostics-offline = Dieser Computer ist nicht verbunden.
diagnostics-outdated = Aktualisiere Zuse auf diesem Computer, um zu sehen, was darauf läuft.
