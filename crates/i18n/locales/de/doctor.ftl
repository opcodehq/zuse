# What `zuse doctor` reports about an installation. Keep commands, flags and product names as they are.

doctor-title_engine = Engine
doctor-title_account = Konto
doctor-title_data_folder = Datenordner
doctor-title_disk_space = Speicherplatz
doctor-title_agents = Agenten
doctor-title_remote_access = Fernzugriff
doctor-title_service = Hintergrunddienst
doctor-version_current = { $version }, aktuell
doctor-version_available = { $version }. Version { $latest } ist verfügbar.
doctor-version_unchecked = { $version }. Nach Updates konnte nicht gesucht werden.
doctor-fix_download = Lade sie von { $url } herunter.
doctor-fix_connection = Prüfe die Internetverbindung und versuche es erneut.
doctor-engine_running = Läuft und antwortet
doctor-engine_older = Version { $version } läuft, aber dieser Befehl ist { $installed }.
doctor-fix_restart = Beende Zuse und öffne es erneut, um die neuere Version zu verwenden.
doctor-fix_reopen = Beende Zuse und öffne es erneut.
doctor-engine_silent = Läuft, antwortet aber nicht auf Port { $port }.
doctor-fix_silent = Beende Zuse und öffne es erneut. Wenn es einen anderen Port verwendet, gib ihn mit `--ipc-port` an.
doctor-engine_stopped = Läuft nicht
doctor-fix_open = Öffne Zuse oder führe `zuse serve` aus.
# $port is a port number, never locale-formatted.
doctor-port_taken = Läuft nicht, und ein anderes Programm verwendet Port { $port }.
doctor-fix_port = Beende dieses Programm oder starte Zuse mit einem anderen `--ipc-port`.
doctor-account_in = Angemeldet
# An account is optional, so this is not a problem.
doctor-account_out = Nicht angemeldet. Zuse funktioniert auch ohne Konto.
doctor-account_damaged = Die gespeicherte Anmeldung kann nicht gelesen werden.
doctor-data_ready = Kann gelesen und beschrieben werden
doctor-data_missing = Noch nicht vorhanden. Zuse legt ihn beim ersten Start an.
doctor-data_denied = Dieser Benutzer kann ihn nicht lesen und beschreiben.
doctor-fix_data = Gib deinem Benutzer Zugriff auf den Ordner oder wähle mit `ZUSE_DATA_DIR` einen anderen.
doctor-disk_free = { $free } frei
doctor-disk_unknown = Der freie Speicherplatz kann nicht gelesen werden.
doctor-fix_disk = Gib Speicherplatz frei. Auf einem vollen Datenträger kann Zuse keine Chats speichern.
# $version is the version of a coding agent such as Codex.
doctor-agent_ready = { $version }, angemeldet
doctor-agent_off = In den Einstellungen deaktiviert
doctor-agent_signed_out = { $version }, nicht angemeldet
doctor-agent_broken = Installiert, startete aber nicht oder nannte keine Version.
doctor-fix_agent_broken = Installiere ihn erneut.
doctor-fix_sign_in = Melde dich in den Einstellungen unter „Lokale Agenten“ an.
# $names lists coding agents that this computer does not have.
doctor-agents_absent = Nicht installiert: { $names }
doctor-agents_none = Es ist kein Coding-Agent installiert.
doctor-fix_agents = Installiere einen in den Einstellungen unter „Lokale Agenten“.
# $command is a command to type in a terminal. Keep the backquotes.
doctor-fix_run = Führe `{ $command }` aus.
doctor-tool_missing = Nicht installiert oder startet nicht.
doctor-fix_install = Installiere es von { $url }.
doctor-remote_off = Aus. Nur dieser Computer kann es verwenden.
# $ways lists networks such as Local network and Tailscale. $count is the number of paired devices.
doctor-remote_on = Ein: { $ways }. Gekoppelte Geräte: { $count }
doctor-remote_account = Zuse-Konto
doctor-remote_waiting = Andere Geräte können sich nur verbinden, solange Zuse läuft.
doctor-remote_failed = Eingeschaltet, aber andere Geräte erreichen diesen Computer nicht.
doctor-fix_remote = Schalte ihn in den Einstellungen unter „Fernzugriff“ aus und wieder ein.
doctor-remote_unknown = Zuse hat nicht gemeldet, wie sich andere Geräte verbinden.
doctor-service_none = Nicht installiert. Zuse läuft, solange die App oder `zuse serve` geöffnet ist.
doctor-service_running = Läuft
# The desktop app and the background service cannot run at the same time.
doctor-service_taken = Installiert, läuft aber nicht, weil Zuse bereits geöffnet ist.
doctor-service_stopped = Installiert, läuft aber nicht.
doctor-service_failed = Installiert, wurde aber mit einem Fehler beendet.
doctor-service_unknown = Das System hat nicht gemeldet, ob er läuft.
doctor-wsl_none = Nicht installiert. Nur für Projekte in Linux nötig.
doctor-wsl_ready = Linux-Distributionen: { $count }
doctor-wsl_silent = Installiert, antwortet aber nicht.
doctor-timeout = Die Antwort hat zu lange gedauert.
doctor-fix_timeout = Führe `zuse doctor` erneut aus, wenn der Computer weniger ausgelastet ist.
doctor-summary_fine = Keine Probleme gefunden.
# The last line of zuse doctor.
doctor-summary_problems = Probleme: { $problems }. Warnungen: { $warnings }.
