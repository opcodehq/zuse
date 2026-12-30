# Rust app additions. Draft translations; native-speaker screen review is pending.

# Context: application-owned interface text; do not translate paths or product names.
native-about_zuse = Über { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-app_updates = App-Updates

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests = Pull Requests

# Context: application-owned interface text; do not translate paths or product names.
native-all_pull_requests = Alle Pull Requests

# Context: application-owned interface text; do not translate paths or product names.
native-open_repository = Repository öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-this_device = Dieses Gerät

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_pull_requests = Pull Requests aktualisieren

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests_to_show = Anzuzeigende Pull Requests

# Context: application-owned interface text; do not translate paths or product names.
native-loading_pull_requests = Pull Requests werden geladen

# Context: application-owned interface text; do not translate paths or product names.
native-clear_search = Suche löschen

# Context: application-owned interface text; do not translate paths or product names.
native-add_comment = Kommentar hinzufügen

# Context: application-owned interface text; do not translate paths or product names.
native-posting_comment = Kommentar wird veröffentlicht

# Context: application-owned interface text; do not translate paths or product names.
native-choose_folder = Ordner auswählen…

# Context: application-owned interface text; do not translate paths or product names.
native-no_repository_selected = Kein Repository ausgewählt

# Context: application-owned interface text; do not translate paths or product names.
native-loading_history = Verlauf wird geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-finding_a_checkout = Arbeitskopie wird gesucht…

# Context: application-owned interface text; do not translate paths or product names.
native-add_project_on_this_device = Projekt auf diesem Gerät hinzufügen

# Context: application-owned interface text; do not translate paths or product names.
native-set_up_dictation = Diktat einrichten

# Context: application-owned interface text; do not translate paths or product names.
native-none = Keine

# Context: application-owned interface text; do not translate paths or product names.
native-settings_sections = Einstellungsbereiche

# Context: application-owned interface text; do not translate paths or product names.
native-drop_here_to_unpin = Zum Lösen hier ablegen

# Context: application-owned interface text; do not translate paths or product names.
native-later = Später

# Context: application-owned interface text; do not translate paths or product names.
native-start_fresh = Neu beginnen

# Context: application-owned interface text; do not translate paths or product names.
native-fork_chat = Chat verzweigen

# Context: transcript, tooltip of the pencil under a message you sent: the chat goes back to before it, and its text returns to the message box.
native-edit_from_here = Ab hier bearbeiten

# Context: dialog title before going back to an earlier message.
native-rewind_title = Ab hier bearbeiten?

# Context: same dialog.
native-rewind_body = Der Chat und sein Agent kehren zum Stand direkt vor dieser Nachricht zurück. Du kannst das rückgängig machen, bis du etwas Neues sendest.

# Context: same dialog, when the agent is working.
native-rewind_stops_work = Der Agent arbeitet noch. Er wird angehalten.

# Context: same dialog, heading of a list of files. $count (number).
native-rewind_files_changed_plural =
    { $count ->
        [one] 1 Datei hat sich seitdem geändert
       *[other] { $count } Dateien haben sich seitdem geändert
    }

# Context: same dialog, last line of that list. $count (number): files not named.
native-rewind_more_files_plural =
    { $count ->
        [one] und 1 weitere
       *[other] und { $count } weitere
    }

# Context: same dialog, under the list of files.
native-rewind_files_note = Beim Zurücksetzen gehen auch deine eigenen Änderungen verloren. Commits, Pushes und alles außerhalb dieses Ordners bleiben.

# Context: same dialog, button: go back and leave the files as they are now.
native-rewind_keep_files = Dateien behalten

# Context: same dialog, button: go back and return the files to how they were before the message.
native-rewind_put_back = Dateien zurücksetzen

# Context: same dialog, button when files stay as they are.
native-rewind_go_back = Zurückgehen

# Context: same dialog, why files can't be put back.
native-rewind_files_no_worktree = Deine Dateien bleiben, wie sie jetzt sind. Zuse kann sie nur in einem Worktree zurücksetzen.

# Context: same dialog, why files can't be put back.
native-rewind_files_shared = Deine Dateien bleiben, wie sie jetzt sind, weil ein anderer Chat diesen Worktree nutzt.

# Context: same dialog, why files can't be put back. A Git merge or rebase stopped at conflicts.
native-rewind_files_conflicts = Deine Dateien bleiben, wie sie jetzt sind, weil ein Merge oder Rebase noch nicht fertig ist.

# Context: same dialog, why files can't be put back.
native-rewind_files_no_copy = Deine Dateien bleiben, wie sie jetzt sind. Zuse hat keine Kopie von ihnen vor dieser Nachricht.

# Context: composer tray, next to Undo. $count (number): sent messages removed from the chat.
native-rewind_went_back_plural =
    { $count ->
        [one] 1 Nachricht zurückgegangen
       *[other] { $count } Nachrichten zurückgegangen
    }

# Context: composer tray, after "Went back 1 message": the files were put back as well.
native-rewind_files_too = Dateien wurden auch zurückgesetzt

# Context: notice after going back or undoing it. $names (string): file paths.
native-rewind_files_left = Unverändert gelassen: { $names }

# Context: notice when an agent chat could not go back to an earlier message. $error (string): why.
native-rewind_failed = Zurückgehen nicht möglich: { $error }

# Context: notice when going back could not be undone. $error (string): why.
native-rewind_undo_failed = Rückgängig machen nicht möglich: { $error }

# Context: application-owned interface text; do not translate paths or product names.
native-preview_generated_image = Generiertes Bild anzeigen

# Context: application-owned interface text; do not translate paths or product names.
native-loading_generated_image = Generiertes Bild wird geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-generated_image_unavailable = Generiertes Bild nicht verfügbar

# Context: application-owned interface text; do not translate paths or product names.
native-loading_saved_conversation = Gespeicherte Unterhaltung wird geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-notice = Hinweis

# Context: application-owned interface text; do not translate paths or product names.
native-voice_unavailable = Sprache nicht verfügbar

# Context: application-owned interface text; do not translate paths or product names.
native-type_on_device = Auf dem Gerät eingeben…

# Context: application-owned interface text; do not translate paths or product names.
native-checking_this_host = Dieser Host wird geprüft…

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agents_to_control_devices = Agenten die Gerätesteuerung erlauben

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agent_control = Agentensteuerung erlauben

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_device = Gerät wird vorbereitet…

# Context: application-owned interface text; do not translate paths or product names.
native-pull_request_sections = Pull-Request-Bereiche

# Context: application-owned interface text; do not translate paths or product names.
native-open_review_comment_on_github = Review-Kommentar auf GitHub öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-or_enter_a_website_address = Oder eine Website-Adresse eingeben

# Context: application-owned interface text; do not translate paths or product names.
native-enter_a_website_address = Website-Adresse eingeben

# Context: application-owned interface text; do not translate paths or product names.
native-go_to_address = Adresse aufrufen

# Context: application-owned interface text; do not translate paths or product names.
native-opens_in_your_default_browser = Wird im Standardbrowser geöffnet

# Context: application-owned interface text; do not translate paths or product names.
native-unarchive_thread = Thread wiederherstellen

# Context: application-owned interface text; do not translate paths or product names.
native-loading_permissions = Berechtigungen werden geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-deny_this_action = Diese Aktion ablehnen

# Context: application-owned interface text; do not translate paths or product names.
native-allow_for_this_chat = Für diesen Chat erlauben

# Context: application-owned interface text; do not translate paths or product names.
native-always_allow_in_this_project = In diesem Projekt immer erlauben

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules = Gespeicherte Berechtigungsregeln…

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules_c6bd67ad = Gespeicherte Berechtigungsregeln

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_chat_choices = Gespeicherte Chat-Auswahl aktualisieren

# Context: application-owned interface text; do not translate paths or product names.
native-dictation = Diktat

# Context: application-owned interface text; do not translate paths or product names.
native-microphone = Mikrofon

# Context: application-owned interface text; do not translate paths or product names.
native-shortcut = Tastenkürzel

# Context: application-owned interface text; do not translate paths or product names.
native-voice = Sprache

# Context: application-owned interface text; do not translate paths or product names.
native-fuzzy_workspace_file_results = Unscharfe Dateisuche im Arbeitsbereich

# Context: application-owned interface text; do not translate paths or product names.
native-showing_the_first_200_matches = Die ersten 200 Treffer werden angezeigt

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_file_tree = Dateibaum des Arbeitsbereichs

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_files = Arbeitsbereichsdateien

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_now = Jetzt aktualisieren

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_workspace_files_now = Arbeitsbereichsdateien jetzt aktualisieren

# Context: application-owned interface text; do not translate paths or product names.
native-keep_open = Geöffnet lassen

# Context: application-owned interface text; do not translate paths or product names.
native-keep_editing = Weiter bearbeiten

# Context: application-owned interface text; do not translate paths or product names.
native-reload_from_disk = Vom Datenträger neu laden

# Context: application-owned interface text; do not translate paths or product names.
native-discard_reload = Verwerfen und neu laden

# Context: application-owned interface text; do not translate paths or product names.
native-open_links_in_zuse = Links in { -brand-name } öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-conversation_width = Unterhaltungsbreite

# Context: application-owned interface text; do not translate paths or product names.
native-background_zoom = Hintergrundzoom

# Context: application-owned interface text; do not translate paths or product names.
native-apply = Anwenden

# Context: application-owned interface text; do not translate paths or product names.
native-close_background_adjustment = Hintergrundanpassung schließen

# Context: application-owned interface text; do not translate paths or product names.
native-imported = Importiert

# Context: application-owned interface text; do not translate paths or product names.
native-linked = Verknüpft

# Context: application-owned interface text; do not translate paths or product names.
native-accent_color = Akzentfarbe

# Context: application-owned interface text; do not translate paths or product names.
native-match_wallpaper_colors = An Hintergrundfarben anpassen

# Context: application-owned interface text; do not translate paths or product names.
native-glass = Glas

# Context: application-owned interface text; do not translate paths or product names.
native-new_thread_background = Hintergrund neuer Threads

# Context: application-owned interface text; do not translate paths or product names.
native-wallpaper_folder = Hintergrundbildordner

# Context: application-owned interface text; do not translate paths or product names.
native-background_effect = Hintergrundeffekt

# Context: application-owned interface text; do not translate paths or product names.
native-check_permissions_again = Berechtigungen erneut prüfen

# Context: application-owned interface text; do not translate paths or product names.
native-appshots = App-Aufnahmen

# Context: application-owned interface text; do not translate paths or product names.
native-capture = Aufnehmen

# Context: application-owned interface text; do not translate paths or product names.
native-rename_device = Gerät umbenennen

# Context: application-owned interface text; do not translate paths or product names.
native-other_devices = Andere Geräte

# Context: application-owned interface text; do not translate paths or product names.
native-autosave = Automatisch speichern

# Context: application-owned interface text; do not translate paths or product names.
native-autosave_delay = Verzögerung beim automatischen Speichern

# Context: application-owned interface text; do not translate paths or product names.
native-show_hidden_and_ignored_files = Versteckte und ignorierte Dateien anzeigen

# Context: application-owned interface text; do not translate paths or product names.
native-session_sounds = Sitzungstöne

# Context: application-owned interface text; do not translate paths or product names.
native-task_completed = Aufgabe abgeschlossen

# Context: application-owned interface text; do not translate paths or product names.
native-input_required = Eingabe erforderlich

# Context: application-owned interface text; do not translate paths or product names.
native-errors_and_disconnections = Fehler und Verbindungsabbrüche

# Context: application-owned interface text; do not translate paths or product names.
native-desktop_notifications = Desktop-Benachrichtigungen

# Context: application-owned interface text; do not translate paths or product names.
native-agent_updates = Agenten-Updates

# Context: application-owned interface text; do not translate paths or product names.
native-only_when_in_the_background = Nur im Hintergrund

# Context: application-owned interface text; do not translate paths or product names.
native-relay = Relay

# Context: application-owned interface text; do not translate paths or product names.
native-start_when_zuse_opens = Beim Öffnen von { -brand-name } starten

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_when_zuse_opens = Relay beim Öffnen von { -brand-name } starten

# Context: application-owned interface text; do not translate paths or product names.
native-relay_url = Relay-URL

# Context: application-owned interface text; do not translate paths or product names.
native-host_credential = Host-Zugangsdaten

# Context: application-owned interface text; do not translate paths or product names.
native-thread_naming = Thread-Benennung

# Context: Git panel: button beside a wand; a model writes the commit message, or the pull request's title and description.
native-git_write = Schreiben

# Context: Git panel: tooltip of the button that writes a commit message from the staged changes.
native-git_write_commit = Nachricht aus den gestagten Änderungen schreiben

# Context: Git panel: the same button when nothing is staged.
native-git_write_stage_first = Änderungen stagen, um eine Nachricht zu schreiben

# Context: Git panel, Create pull request: tooltip of the button that writes both fields.
native-git_write_pull_request = Titel und Beschreibung schreiben

# Context: Git panel: written text took the place of what the person had typed. Followed by an Undo button.
native-git_write_replaced = Dein Text wurde ersetzt.

# Context: Git panel: the reply could not be used.
native-git_write_failed = Der Text konnte nicht gelesen werden. Versuche es erneut.

# Context: Git panel: no text came in time.
native-git_write_timed_out = Das Schreiben hat zu lange gedauert. Versuche es erneut.

# Context: Git panel, number of changed files. $count (number).
native-git_changes_plural =
    { $count ->
        [one] 1 Änderung
       *[other] { $count } Änderungen
    }

# Context: Git panel, how many of the changed files are staged. $count (string).
native-git_staged = { $count } gestagt

# Context: Git panel, button that commits the staged files. $count (number).
native-git_commit_files_plural =
    { $count ->
        [one] 1 Datei committen
       *[other] { $count } Dateien committen
    }

# Context: Create pull request, the base branch field while it is empty.
native-git_default_branch = Standard-Branch

# Context: Create pull request, the button that opens it.
native-git_create = Erstellen

# Context: Create pull request, link that shows a field for another base repository.
native-git_other_repository = Anderes Repository …

# Context: Diff tab, title when a branch has no changes. $base (string): branch it is compared with.
native-diff_nothing_new = Nichts Neues im Vergleich zu { $base }

# Context: Diff tab, title when the branch itself is the base and has no changes. $base (string).
native-diff_nothing_new_on = Nichts Neues auf { $base }

# Context: Diff tab, line under the title when there are no changes.
native-diff_nothing_new_hint = Bearbeitungen und Commits erscheinen hier.

# Context: Diff tab, title when the working tree is clean.
native-diff_all_committed = Alles ist committet

# Context: Diff tab, title when the latest turn changed no files.
native-diff_nothing_this_turn = Keine Änderungen in dieser Runde

# Context: Diff tab, button under an empty view.
native-diff_show_branch = Branch-Änderungen anzeigen

# Context: Settings, General: heading for the short text Zuse writes itself.
native-writing = Schreiben

# Context: Settings, General: the model that writes short text.
native-writing_model = Schreibmodell

# Context: Settings, General: under "Writing model".
native-writing_model_description = Benennt Threads und schreibt Commit-Nachrichten und Pull Requests. Standardmäßig übernimmt das der Agent des jeweiligen Threads mit einem kleinen Modell.

# Context: Settings, General: the person's own instructions for written commit messages and pull requests.
native-git_instructions = Anweisungen für Commits und Pull Requests

# Context: Settings, General: under "Commit and pull request instructions".
native-git_instructions_description = Gelten immer, wenn Zuse auf diesem Computer eine Commit-Nachricht oder einen Pull Request schreibt.

# Context: Settings, General: example instructions in the empty field.
native-git_instructions_placeholder = Zum Beispiel: Conventional Commits verwenden und Beschreibungen kurz halten.

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_naming_choice = Gespeicherte Namensauswahl aktualisieren

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_folder = Diesen Ordner verwenden

# Context: application-owned interface text; do not translate paths or product names.
native-use_the_default_worktree_location = Standardort für Worktrees verwenden

# Context: application-owned interface text; do not translate paths or product names.
native-choose_worktree_folder = Worktree-Ordner auswählen

# Context: application-owned interface text; do not translate paths or product names.
native-custom_worktree_location = Benutzerdefinierter Worktree-Ort

# Context: application-owned interface text; do not translate paths or product names.
native-retry_loading_accounts = Konten erneut laden

# Context: application-owned interface text; do not translate paths or product names.
native-delete_cloud_chat = Cloud-Chat löschen?

# Context: application-owned interface text; do not translate paths or product names.
native-copy_install_command = Installationsbefehl kopieren

# Context: application-owned interface text; do not translate paths or product names.
native-retry_updates = Updates erneut versuchen

# Context: application-owned interface text; do not translate paths or product names.
native-hosted_plugins = Gehostete Plugins

# Context: application-owned interface text; do not translate paths or product names.
native-send_messages_with = Nachrichten senden mit

# Context: application-owned interface text; do not translate paths or product names.
native-compact_mode = Kompaktmodus

# Context: application-owned interface text; do not translate paths or product names.
native-compact_model_picker = Kompakte Modellauswahl

# Context: application-owned interface text; do not translate paths or product names.
native-stop_agent_with_escape = Agent mit Escape stoppen

# Context: application-owned interface text; do not translate paths or product names.
native-stop_active_agent_with_escape = Aktiven Agenten mit Escape stoppen

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer = Direkt steuern

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer_description = Enter sendet sofort an einen laufenden Agenten. Alt+Enter reiht immer ein.

# Context: application-owned interface text; do not translate paths or product names.
native-steer_message = Nachricht zum Steuern senden

# Context: application-owned interface text; do not translate paths or product names.
native-press_esc_again_to_clear = Zum Leeren erneut Esc drücken

# Context: application-owned interface text; do not translate paths or product names.
native-draft_stashed = Entwurf zurückgelegt

# Context: application-owned interface text; do not translate paths or product names.
native-stashed_drafts = Zurückgelegte Entwürfe

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_stashed = Noch nichts zurückgelegt

# Context: application-owned interface text; do not translate paths or product names.
native-search_sent_messages = Gesendete Nachrichten durchsuchen…

# Context: application-owned interface text; do not translate paths or product names.
native-sent_messages = Gesendete Nachrichten

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_messages = Keine passenden Nachrichten

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_to_search = Noch keine gesendeten Nachrichten

# Context: application-owned interface text; do not translate paths or product names.
native-remove_attachments_before_stashing = Entferne die Anhänge, bevor du diesen Entwurf zurücklegst.

# Context: application-owned interface text; do not translate paths or product names.
native-emoji = Emoji

# Context: application-owned interface text; do not translate paths or product names.
native-open_pull_requests_in = Pull Requests öffnen in

# Context: application-owned interface text; do not translate paths or product names.
native-move_chats_and_settings_from_electron = Chats und Einstellungen aus Electron übertragen

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron = Aus Electron importieren

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron_f24edf6b = Aus Electron importieren…

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_sync = Arbeitsbereichssynchronisierung

# Context: application-owned interface text; do not translate paths or product names.
native-delete_action = Aktion löschen

# Context: application-owned interface text; do not translate paths or product names.
native-drop_sessions_here = Sitzungen hier ablegen

# Context: application-owned interface text; do not translate paths or product names.
native-switching = Wechsel läuft…

# Context: application-owned interface text; do not translate paths or product names.
native-new_side_chat = Neuer Nebenchat

# Context: application-owned interface text; do not translate paths or product names.
native-add_action = Aktion hinzufügen

# Context: application-owned interface text; do not translate paths or product names.

# Context: application-owned interface text; do not translate paths or product names.
native-open_voice = Sprachfunktion öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-end_voice = Sprachfunktion beenden

# Context: application-owned interface text; do not translate paths or product names.
native-create_private_github_repository = Privates GitHub-Repository erstellen

# Context: application-owned interface text; do not translate paths or product names.
native-clone_from_url = Von URL klonen

# Context: application-owned interface text; do not translate paths or product names.
native-load_more_repositories = Weitere Repositories laden

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspace_details = Cloud-Arbeitsbereichsdetails

# Context: application-owned interface text; do not translate paths or product names.
native-pause_workspace = Arbeitsbereich pausieren

# Context: application-owned interface text; do not translate paths or product names.
native-copy_local_sync_folder = Lokalen Synchronisierungsordner kopieren

# Context: application-owned interface text; do not translate paths or product names.
native-retry_sync = Synchronisierung erneut versuchen

# Context: application-owned interface text; do not translate paths or product names.
native-view_options = Anzeigeoptionen

# Context: application-owned interface text; do not translate paths or product names.
native-create_section = Abschnitt erstellen

# Context: application-owned interface text; do not translate paths or product names.
native-clear_project_filter = Projektfilter löschen

# Context: application-owned interface text; do not translate paths or product names.
native-filter_by_project = Nach Projekt filtern

# Context: application-owned interface text; do not translate paths or product names.
native-loading_locations = Orte werden geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-cleaning_up_local_files = Lokale Dateien werden bereinigt…

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_project = Projekt öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-open_folder = Ordner öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-open_terminal = Terminal öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-loading_files = Dateien werden geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-open_visual = Visualisierung öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-reopen_visual = Visualisierung erneut öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-opening_visual = Visualisierung wird geöffnet…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_group = Interaktive Gruppe

# Context: application-owned interface text; do not translate paths or product names.
native-visual_tabs = Visualisierungs-Tabs

# Context: application-owned interface text; do not translate paths or product names.
native-unsupported_visual_element = Nicht unterstütztes visuelles Element

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_canvas = Zeichenfläche wird vorbereitet…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_canvas = Interaktive Zeichenfläche

# Context: application-owned interface text; do not translate paths or product names.
native-end_call = Anruf beenden

# Context: application-owned interface text; do not translate paths or product names.
native-resize_sidebar = Seitenleiste skalieren

# Context: application-owned interface text; do not translate paths or product names.
native-managed_by_this_computer = Von diesem Computer verwaltet

# Context: application-owned interface text; do not translate paths or product names.
native-browse_folders = Ordner durchsuchen

# Context: application-owned interface text; do not translate paths or product names.
native-use_default = Standard verwenden

# Context: application-owned interface text; do not translate paths or product names.
native-loading_folders = Ordner werden geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-no_subfolders = Keine Unterordner

# Context: application-owned interface text; do not translate paths or product names.
native-enlarge_image = Bild vergrößern

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_preview = Vorschau wird vorbereitet…

# Context: application-owned interface text; do not translate paths or product names.
native-could_not_render_this_preview = Diese Vorschau konnte nicht angezeigt werden.

# Context: application-owned interface text; do not translate paths or product names.
native-load_preview = Vorschau laden

# Context: application-owned interface text; do not translate paths or product names.
native-image_preview = Bildvorschau

# Context: application-owned interface text; do not translate paths or product names.
native-review_interrupted_tools = Unterbrochene Tools prüfen

# Context: application-owned interface text; do not translate paths or product names.
native-copy_full_input = Vollständige Eingabe kopieren

# Context: application-owned interface text; do not translate paths or product names.
native-authorize_retry_after_inspection = Nach Prüfung erneuten Versuch erlauben

# Context: application-owned interface text; do not translate paths or product names.
native-save_inspected_outcome = Geprüftes Ergebnis speichern

# Context: application-owned interface text; do not translate paths or product names.
native-copy_page = Seite kopieren

# Context: application-owned interface text; do not translate paths or product names.
native-loading_tool_details = Tool-Details werden geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_read = Lesen erneut versuchen

# Context: application-owned interface text; do not translate paths or product names.
native-continue_in_browser = Im Browser fortfahren

# Context: application-owned interface text; do not translate paths or product names.
native-built_in = Integriert

# Context: application-owned interface text; do not translate paths or product names.
native-agent_actions = Agentenaktionen

# Context: application-owned interface text; do not translate paths or product names.
native-open_in_workspace = Im Arbeitsbereich öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-web_preview = Webvorschau

# Context: application-owned interface text; do not translate paths or product names.
native-loading_page = Seite wird geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-delete_permanently = Endgültig löschen

# Context: application-owned interface text; do not translate paths or product names.
native-saved_chats = Gespeicherte Chats

# Context: application-owned interface text; do not translate paths or product names.
native-no_threads_in_this_project = Keine Threads in diesem Projekt

# Context: application-owned interface text; do not translate paths or product names.
native-context_window_usage = Kontextfensternutzung

# Context: application-owned interface text; do not translate paths or product names.
native-context = Kontext

# Context: application-owned interface text; do not translate paths or product names.
native-window_used = Genutztes Fenster

# Context: application-owned interface text; do not translate paths or product names.
native-preparing = Vorbereitung…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_selection = Quellenauswahl erneut versuchen

# Context: application-owned interface text; do not translate paths or product names.
native-clear_selected_source = Ausgewählte Quelle entfernen

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_list = Quellenliste erneut laden

# Context: application-owned interface text; do not translate paths or product names.
native-enable_plugin = Plugin aktivieren

# Context: application-owned interface text; do not translate paths or product names.
native-back_to_settings = Zurück zu Einstellungen

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_preset = Abschlusston-Voreinstellung

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_presets = Abschlusston-Voreinstellungen

# Context: application-owned interface text; do not translate paths or product names.
native-return_to_controller = Zur Steuerung zurückkehren

# Context: application-owned interface text; do not translate paths or product names.
native-forget_paired_access = Gekoppelten Zugang vergessen

# Context: application-owned interface text; do not translate paths or product names.
native-waiting = Warten…

# Context: application-owned interface text; do not translate paths or product names.
native-copy_url = URL kopieren

# Context: application-owned interface text; do not translate paths or product names.
native-local_stdio = Lokal (stdio)

# Context: application-owned interface text; do not translate paths or product names.
native-dismiss_archive_error = Archivierungsfehler schließen

# Context: application-owned interface text; do not translate paths or product names.
native-reduce_motion = Bewegung reduzieren

# Context: application-owned interface text; do not translate paths or product names.
native-motion = Bewegung

# Context: application-owned interface text; do not translate paths or product names.
native-pause_animations_in_background = Animationen im Hintergrund pausieren

# Context: application-owned interface text; do not translate paths or product names.
native-provider_usage = Anbieternutzung

# Context: application-owned interface text; do not translate paths or product names.
native-no_provider_accounts_yet = Noch keine Anbieterkonten

# Context: application-owned interface text; do not translate paths or product names.
native-project_actions = Projektaktionen

# Context: application-owned interface text; do not translate paths or product names.
native-icon = Symbol

# Context: application-owned interface text; do not translate paths or product names.
native-run_on_worktree_creation = Bei Worktree-Erstellung ausführen

# Context: application-owned interface text; do not translate paths or product names.
native-runs_on_new_worktrees = Wird in neuen Worktrees ausgeführt

# Context: application-owned interface text; do not translate paths or product names.
native-available_in_project_files = In Projektdateien verfügbar

# Context: application-owned interface text; do not translate paths or product names.
native-review_and_import = Prüfen und importieren

# Context: application-owned interface text; do not translate paths or product names.
native-loading_project_actions = Projektaktionen werden geladen…

# Context: application-owned interface text; do not translate paths or product names.
native-account_actions = Kontoaktionen

# Context: application-owned interface text; do not translate paths or product names.
native-restore_draft = Entwurf wiederherstellen

# Context: application-owned interface text; do not translate paths or product names.
native-provider_update_policy = Anbieter-Update-Richtlinie

# Context: application-owned interface text; do not translate paths or product names.
native-open_on_github = Auf GitHub öffnen

# Context: application-owned interface text; do not translate paths or product names.
native-no_checks_reported = Keine Prüfungen gemeldet.

# Context: application-owned interface text; do not translate paths or product names.
native-no_pull_requests_in_this_view = Keine Pull Requests in dieser Ansicht.

# Context: application-owned interface text; do not translate paths or product names.
native-check_host = Host prüfen

# Context: application-owned interface text; do not translate paths or product names.
native-checked = Geprüft

# Context: application-owned interface text; do not translate paths or product names.
native-install_agent = Agent installieren

# Context: application-owned interface text; do not translate paths or product names.
native-local_synced = Lokal (synchronisiert)

# Context: application-owned interface text; do not translate paths or product names.
native-title_model = Titelmodell

# Context: application-owned interface text; do not translate paths or product names.
native-follow_thread_agent = Thread-Agent folgen

# Context: application-owned interface text; do not translate paths or product names.
native-latest_turn = Letzter Durchgang

# Context: application-owned interface text; do not translate paths or product names.
native-history = Verlauf

# Context: application-owned interface text; do not translate paths or product names.
native-checking_changes = Änderungen werden geprüft…

# Context: application-owned interface text; do not translate paths or product names.
native-agent_provider_updates = Agentenanbieter-Updates

# Context: application-owned interface text; do not translate paths or product names.
native-review = Überprüfung

# Context: application-owned interface text; do not translate paths or product names.
native-new_messages_join_the_queue = Neue Nachrichten werden eingereiht

# Context: application-owned interface text; do not translate paths or product names.
native-attach_images_or_files = Bilder oder Dateien anhängen

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_connections = Plugins und Verbindungen

# Context: application-owned interface text; do not translate paths or product names.
native-sessions = Sitzungen

# Context: application-owned interface text; do not translate paths or product names.
native-folder_on_connected_host = Ordner auf verbundenem Host

# Context: application-owned interface text; do not translate paths or product names.
native-use_folder = Ordner verwenden

# Context: application-owned interface text; do not translate paths or product names.
native-delete_image = Image löschen

# Context: application-owned interface text; do not translate paths or product names.
native-view_boxd_build_logs = boxd-Buildprotokolle anzeigen

# Context: application-owned interface text; do not translate paths or product names.
native-no_image_builds_yet = Noch keine Image-Builds.

# Context: application-owned interface text; do not translate paths or product names.
native-runtime = Laufzeit

# Context: application-owned interface text; do not translate paths or product names.
native-your_account_plugins_are_available_when_you_sign_in_with_the_same_zuse_account = Ihre Konto-Plugins sind verfügbar, wenn Sie sich mit demselben { -brand-name }-Konto anmelden.

# Context: application-owned interface text; do not translate paths or product names.
native-electron_only_preferences_were_preserved_with_the_backup_they_have_not_been_appl_1276c192 = Electron-spezifische Einstellungen wurden gesichert und nicht als GPUI-Einstellungen übernommen.

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_are_backed_up_command_based_electron_plugins_are_not_ye_76dff728 = Lokale Plugin-Definitionen wurden gesichert. Befehlsbasierte Electron-Plugins werden in GPUI noch nicht unterstützt.

# Context: application-owned interface text; do not translate paths or product names.
native-you_can_retry_an_interrupted_import_without_duplicating_chats = Ein unterbrochener Import kann ohne doppelte Chats wiederholt werden.

# Context: application-owned interface text; do not translate paths or product names.
native-looking_for_electron_data = Electron-Daten werden gesucht…

# Context: application-owned interface text; do not translate paths or product names.
native-no_electron_profile_was_detected_on_this_computer = Auf diesem Computer wurde kein Electron-Profil gefunden.

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_will_be_backed_up_command_based_electron_plugins_are_no_37441bc7 = Lokale Plugin-Definitionen werden gesichert. Befehlsbasierte Electron-Plugins werden in GPUI noch nicht unterstützt.

# Context: application-owned interface text; do not translate paths or product names.
native-imported_settings_replace_matching_gpui_preferences_other_gpui_preferences_stay_3e190ea2 = Importierte Einstellungen ersetzen entsprechende GPUI-Einstellungen. Andere GPUI-Einstellungen bleiben bestehen.

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_participants_you_can_type_any_username = Keine passenden Teilnehmer. Sie können einen beliebigen @username eingeben.

# Context: application-owned interface text; do not translate paths or product names.
native-inspect_the_tool_and_its_effects_before_authorizing_a_retry_saving_a_review_does_e9dcec1f = Prüfen Sie das Tool und seine Auswirkungen, bevor Sie einen erneuten Versuch erlauben. Das Speichern der Prüfung führt nichts aus.

# Context: application-owned interface text; do not translate paths or product names.
native-no_uncertain_tool_outcomes_remain = Keine unklaren Tool-Ergebnisse mehr vorhanden.

# Context: application-owned interface text; do not translate paths or product names.
native-let_agents_inspect_and_interact_with_the_device_in_this_chat = Agenten dürfen das Gerät in diesem Chat untersuchen und bedienen.

# Context: application-owned interface text; do not translate paths or product names.
native-checking_simulator_tools_on_the_chat_s_host = Simulator-Tools auf dem Host des Chats werden geprüft…

# Context: application-owned interface text; do not translate paths or product names.
native-your_app_right_beside_your_chat = Ihre App direkt neben Ihrem Chat

# Context: application-owned interface text; do not translate paths or product names.
native-run_an_ios_simulator_or_android_emulator_on_this_chat_s_host = Führen Sie einen iOS-Simulator oder Android-Emulator auf dem Host dieses Chats aus.

# Context: application-owned interface text; do not translate paths or product names.
native-no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh = Keine Geräte gefunden. Erstellen Sie einen Simulator in Xcode oder ein AVD in Android Studio und aktualisieren Sie.

# Context: application-owned interface text; do not translate paths or product names.
native-inline_review_threads_are_unavailable_refresh_or_open_this_pull_request_on_githu_857cf31e = Inline-Review-Threads sind nicht verfügbar. Aktualisieren Sie oder öffnen Sie diesen Pull Request auf GitHub.

# Context: application-owned interface text; do not translate paths or product names.
native-localhost_opens_on_this_device_open_a_detected_preview_from_a_new_tab_to_reach_y_6c40a9dc = Localhost öffnet sich auf diesem Gerät. Öffnen Sie eine erkannte Vorschau in einem neuen Tab, um das andere Gerät zu erreichen.

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_permissions_yet_choose_always_allow_on_an_approval_prompt_to_save_one = Noch keine gespeicherten Berechtigungen. Wählen Sie in einer Anfrage Immer erlauben, um eine zu speichern.

# Context: application-owned interface text; do not translate paths or product names.
native-only_allow_once_is_available_for_this_request = Für diese Anfrage ist nur Einmal erlauben verfügbar.

# Context: application-owned interface text; do not translate paths or product names.
native-large_file_preview_is_truncated_and_read_only = Die Vorschau der großen Datei ist gekürzt und schreibgeschützt.

# Context: application-owned interface text; do not translate paths or product names.
native-zuse_finds_light_and_dark_variants_automatically = { -brand-name } erkennt helle und dunkle Varianten automatisch.

# Context: application-owned interface text; do not translate paths or product names.
native-themes_colors_fonts_and_motion_for_this_app = Themes, Farben, Schriften und Animationen dieser App.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_your_system_or_pin_a_light_or_dark_scheme = Systemeinstellung folgen oder ein helles bzw. dunkles Schema festlegen.

# Context: application-owned interface text; do not translate paths or product names.
native-capture_an_app_window_and_attach_it_to_a_chat = Ein App-Fenster aufnehmen und an einen Chat anhängen.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_new_chats_start = Festlegen, wie neue Chats starten.

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_computer_from_your_phone_a_browser_or_another_computer = Diesen Computer vom Telefon, Browser oder einem anderen Computer aus verwenden.

# Context: application-owned interface text; do not translate paths or product names.
native-how_the_file_editor_saves_wraps_and_lists_files = Speichern, Zeilenumbruch und Dateiauflistung im Editor.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_when_zuse_alerts_you_about_agent_activity = Festlegen, wann { -brand-name } Sie über Agentenaktivitäten informiert.

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_once_to_save_its_configuration = Relay einmal starten, um die Konfiguration zu speichern.

# Context: application-owned interface text; do not translate paths or product names.
native-leave_both_fields_blank_to_resume_the_saved_relay = Beide Felder leer lassen, um das gespeicherte Relay fortzusetzen.

# Context: application-owned interface text; do not translate paths or product names.
native-private_token_file_on_this_computer = Private Token-Datei auf diesem Computer.

# Context: application-owned interface text; do not translate paths or product names.
native-name_threads_with_the_session_agent = Threads mit dem Sitzungsagenten benennen

# Context: application-owned interface text; do not translate paths or product names.
native-retry_thread_naming_settings = Thread-Benennungseinstellungen erneut laden

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_defaults_and_your_personal_app_preferences = Arbeitsbereichsstandards und persönliche App-Einstellungen.

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_a_newer_version_of_zuse = Nach einer neueren Version von { -brand-name } suchen.

# Context: application-owned interface text; do not translate paths or product names.
native-updates_itself_from_package_manager = Mit { $manager } installiert. { -brand-name } aktualisiert sich selbst, brew upgrade funktioniert auch.

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager = Mit { $manager } installiert. Zum Aktualisieren ausführen: { $command }

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager_steps = { -brand-name } wurde mit { $manager } installiert. Führen Sie zum Aktualisieren { $command } in einem Terminal aus. Eine neue Version kann dort erst nach einigen Tagen verfügbar sein.

# Context: application-owned interface text; do not translate paths or product names.
native-copy_update_command = Befehl kopieren

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on = Installationen, Anmeldungen und verwendete Abonnements der Anbieter prüfen.

# Context: application-owned interface text; do not translate paths or product names.
native-only_workspace_administrators_can_manage_these_connections = Nur Arbeitsbereichsadministratoren können diese Verbindungen verwalten.

# Context: application-owned interface text; do not translate paths or product names.
native-connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat = Tools aus dem Katalog verbinden, damit Agenten sie in jedem Chat verwenden können.

# Context: application-owned interface text; do not translate paths or product names.
native-applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace = Gilt bei der ersten Plugin-Nutzung im Chat. Bestehende Plugin-Sitzungen behalten ihren Arbeitsbereich.

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat = Plugins geben Agenten in jedem Chat Zugriff auf Ihre vorhandenen Tools.

# Context: application-owned interface text; do not translate paths or product names.
native-this_workspace_is_on_another_computer = Dieser Arbeitsbereich befindet sich auf einem anderen Computer

# Context: application-owned interface text; do not translate paths or product names.
native-group_sessions_however_you_like = Sitzungen beliebig gruppieren

# Context: application-owned interface text; do not translate paths or product names.
native-choose_a_known_repository_or_enter_a_path_on_the_engine_host = Ein bekanntes Repository auswählen oder einen Pfad auf dem Engine-Host eingeben.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_file_preview_editing_is_disabled = Teilweise Dateivorschau · Bearbeitung deaktiviert

# Context: application-owned interface text; do not translate paths or product names.
native-choose_where_new_worktrees_are_created_on_this_computer_existing_threads_keep_th_3906f74d = Speicherort neuer Worktrees auf diesem Computer wählen. Bestehende Threads behalten ihre Ordner.

# Context: application-owned interface text; do not translate paths or product names.
native-local_storage_for_new_agent_worktrees = Lokaler Speicher für neue Agenten-Worktrees.

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_read_or_change_this_computer_s_worktree_location = Erneut verbinden, um den Worktree-Ort dieses Computers zu lesen oder zu ändern.

# Context: application-owned interface text; do not translate paths or product names.
native-this_folder_has_more_entries_enter_a_specific_path_to_open_it = Dieser Ordner enthält weitere Einträge. Zum Öffnen einen konkreten Pfad eingeben.

# Context: application-owned interface text; do not translate paths or product names.
native-remove_this_thread_from_the_workspace_this_cannot_be_undone_here_project_files_are_kept = Diesen Thread aus dem Arbeitsbereich entfernen? Dies kann hier nicht rückgängig gemacht werden. Projektdateien bleiben erhalten.

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_manage_this_thread = Erneut verbinden, um diesen Thread zu verwalten.

# Context: application-owned interface text; do not translate paths or product names.
native-this_thread_is_no_longer_in_the_workspace = Dieser Thread befindet sich nicht mehr im Arbeitsbereich.

# Context: application-owned interface text; do not translate paths or product names.
native-saved_variables_will_be_cleared = Gespeicherte Variablen werden gelöscht.

# Context: application-owned interface text; do not translate paths or product names.
native-detailed_output_is_unavailable_for_this_result = Für dieses Ergebnis ist keine detaillierte Ausgabe verfügbar.

# Context: application-owned interface text; do not translate paths or product names.
native-embedded_pages_are_unavailable_in_this_browser_open_the_url_in_a_new_tab = Eingebettete Seiten sind in diesem Browser nicht verfügbar. Öffnen Sie die URL in einem neuen Tab.

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_running_project_preview_above_or_enter_a_website_address = Oben eine laufende Projektvorschau öffnen oder eine Website-Adresse eingeben.

# Context: application-owned interface text; do not translate paths or product names.
native-project_proxy_urls_are_local_to_the_execution_computer_use_a_published_url_from_f4d971d6 = Projekt-Proxy-URLs sind lokal auf dem ausführenden Computer. Verwenden Sie in diesem Browser eine veröffentlichte URL.

# Context: application-owned interface text; do not translate paths or product names.
native-this_permanently_removes_all_conversations_cloud_files_and_recovery_backups_for_cb2de551 = Alle Unterhaltungen, Cloud-Dateien und Wiederherstellungssicherungen dieses Chats werden endgültig gelöscht. Dies kann nicht rückgängig gemacht werden.

# Context: application-owned interface text; do not translate paths or product names.
native-push_this_branch_first_blank_base_and_repository_use_hosted_defaults = Diesen Branch zuerst pushen. Leere Basis- und Repository-Felder verwenden die gehosteten Standardwerte.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_status_actions_are_unavailable = Unvollständiger Status. Aktionen nicht verfügbar.

# Context: application-owned interface text; do not translate paths or product names.
native-save_local_edits_before_returning_to_your_controller = Lokale Änderungen speichern, bevor Sie zur Steuerung zurückkehren.

# Context: application-owned interface text; do not translate paths or product names.
native-this_reloads_the_tab_save_local_drafts_first = Dadurch wird der Tab neu geladen. Zuerst lokale Entwürfe speichern.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_the_app_animates = App-Animationen festlegen.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_system_motion_preferences_keep_animations_still_or_allow_motion = Systemeinstellungen folgen, Animationen anhalten oder Bewegung erlauben.

# Context: application-owned interface text; do not translate paths or product names.
native-keep_animations_still_while_the_app_is_out_of_focus = Animationen anhalten, wenn die App nicht fokussiert ist.

# Context: application-owned interface text; do not translate paths or product names.
native-usage_and_plan_information_reported_by_your_signed_in_agents = Nutzungs- und Tarifinformationen Ihrer angemeldeten Agenten.

# Context: application-owned interface text; do not translate paths or product names.
native-sign_in_to_an_agent_to_see_its_plan_and_usage_here = Bei einem Agenten anmelden, um hier Tarif und Nutzung zu sehen.

# Context: application-owned interface text; do not translate paths or product names.
native-save_commands_for_this_project_and_run_them_in_the_selected_thread_s_checkout = Befehle für dieses Projekt speichern und in der Arbeitskopie des ausgewählten Threads ausführen.

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_thread_in_a_project_to_manage_its_actions = Einen Thread in einem Projekt öffnen, um dessen Aktionen zu verwalten.

# Context: application-owned interface text; do not translate paths or product names.
native-commands_run_only_when_you_choose_run_or_when_enabled_for_new_worktrees = Befehle werden nur bei Auswahl von Ausführen oder bei Aktivierung für neue Worktrees ausgeführt.

# Context: application-owned interface text; do not translate paths or product names.
native-run_this_setup_command_when_a_new_worktree_is_created = Diesen Einrichtungsbefehl beim Erstellen eines neuen Worktrees ausführen.

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_actions_yet_add_a_command_or_import_one_below = Noch keine gespeicherten Aktionen. Unten einen Befehl hinzufügen oder importieren.

# Context: application-owned interface text; do not translate paths or product names.
native-read_only_preview_restore_this_chat_to_continue_working = Schreibgeschützte Vorschau. Diesen Chat wiederherstellen, um weiterzuarbeiten.

# Context: application-owned interface text; do not translate paths or product names.
native-usage_not_reported_for_this_account = Für dieses Konto wurde keine Nutzung gemeldet.

# Context: application-owned interface text; do not translate paths or product names.
native-recovered_drafts_review_chat_and_queue_before_restoring = Wiederhergestellte Entwürfe · Vor dem Wiederherstellen Chat und Warteschlange prüfen

# Context: application-owned interface text; do not translate paths or product names.
native-choose_which_agent_and_model_automatically_name_new_threads_on_this_computer = Agent und Modell für die automatische Benennung neuer Threads auf diesem Computer wählen.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_the_thread_s_agent_or_choose_a_specific_model_this_does_not_change_your_chat_model = Dem Thread-Agenten folgen oder ein bestimmtes Modell wählen. Das Chat-Modell wird nicht geändert.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_snapshot_refresh_to_check_for_more_changes = Unvollständiger Stand — aktualisieren, um weitere Änderungen zu prüfen.

# Context: application-owned interface text; do not translate paths or product names.
native-this_removes_the_saved_cloud_image_and_stops_its_storage_charges_existing_worksp_8658360a = Das gespeicherte Cloud-Image wird entfernt und seine Speicherkosten enden. Bestehende Arbeitsbereiche, Unterhaltungen und Dateien bleiben erhalten. Erstellen Sie vor neuen Arbeitsbereichen ein neues Image.

# Context: application-owned interface text; do not translate paths or product names.
native-undo = Rückgängig

# Context: application-owned interface text; do not translate paths or product names.
native-redo = Wiederholen

# Context: application-owned interface text; do not translate paths or product names.
native-cut = Ausschneiden

# Context: application-owned interface text; do not translate paths or product names.
native-paste = Einfügen

# Context: application-owned interface text; do not translate paths or product names.
native-select_all = Alles auswählen

# Context: application-owned interface text; do not translate paths or product names.
native-hide_zuse = { -brand-name } ausblenden

# Context: application-owned interface text; do not translate paths or product names.
native-hide_others = Andere ausblenden

# Context: application-owned interface text; do not translate paths or product names.
native-show_all = Alle einblenden

# Context: application-owned interface text; do not translate paths or product names.
native-quit_zuse = { -brand-name } beenden

# Context: application-owned interface text; do not translate paths or product names.
native-minimize = Minimieren

# Context: application-owned interface text; do not translate paths or product names.
native-zoom = Vergrößern

# Context: application-owned interface text; do not translate paths or product names.
native-close_window = Fenster schließen

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_system = Darstellung: System

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_light = Darstellung: Hell

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_dark = Darstellung: Dunkel

# Context: application-owned interface text; do not translate paths or product names.
native-services = Dienste

# Context: application-owned interface text; do not translate paths or product names.
native-loading_diff = Diff wird geladen

# Context: application-owned interface text; do not translate paths or product names.
native-merging = Wird zusammengeführt

# Context: application-owned interface text; do not translate paths or product names.
native-requirements = VORAUSSETZUNGEN

# Context: application-owned interface text; do not translate paths or product names.
native-load_more = Mehr laden…

# Context: application-owned interface text; do not translate paths or product names.
native-discard_changes = Änderungen verwerfen

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_updates = Nach Updates suchen

# Context: application-owned interface text; do not translate paths or product names.
native-usage_appears_after_the_first_response = Die Nutzung wird nach der ersten Antwort angezeigt.

# Context: application-owned interface text; do not translate paths or product names.
native-agent_access = AGENTENZUGRIFF

# Context: application-owned interface text; do not translate paths or product names.
native-delete_saved_image = Gespeichertes Image löschen?

# Context: application-owned interface text; do not translate paths or product names.
native-previous_builds = Vorherige Builds

# Context: application-owned interface text; do not translate paths or product names.
native-light = Hell

# Context: application-owned interface text; do not translate paths or product names.
native-dark = Dunkel

# Context: application-owned interface text; do not translate paths or product names.
native-keyboard_shortcuts_for_the_browser_workspace = Tastenkürzel für den Browser-Arbeitsbereich.

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e = Installationen, Anmeldungen und verwendete Abonnements der Anbieter prüfen.

# Context: application-owned interface text; do not translate paths or product names.
native-your_zuse_account_and_the_tools_shared_across_your_agents = Ihr { -brand-name }-Konto und die von Ihren Agenten gemeinsam genutzten Tools.

# Context: application-owned interface text; do not translate paths or product names.
native-provider_accounts_plans_and_current_usage = Anbieterkonten, Tarife und aktuelle Nutzung.

# Context: application-owned interface text; do not translate paths or product names.
native-read_saved_conversations_or_restore_them_to_your_workspace = Gespeicherte Unterhaltungen lesen oder im Arbeitsbereich wiederherstellen.

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces_beta = Cloud-Arbeitsbereiche (Beta)

# Context: application-owned interface text; do not translate paths or product names.
native-no_other_computers_yet = Noch keine anderen Computer

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces = Cloud-Arbeitsbereiche

# Context: application-owned interface text; do not translate paths or product names.
native-accounts_usage = Konten und Nutzung

# Context: application-owned interface text; do not translate paths or product names.
native-connect_github_and_your_coding_agents_then_keep_work_running_when_this_app_is_closed = GitHub und Ihre Coding-Agenten verbinden, damit die Arbeit bei geschlossener App weiterläuft.

# Product name remains unchanged in every language.
-brand-name = Zuse

# Label, accessibility name and preview notice belong to the language control.
native-language_settings = { common-language }
    .aria-label = { common-language }
    .description = { common-draftNotice }

# Context: application-owned interface text.
native-partial_changes = Unvollständiger Stand — einige Änderungen konnten nicht geladen werden.

# Context: application-owned interface text.
native-copy_checkout = Checkout-Befehl kopieren

# Context: application-owned interface text.
native-base_conflicts = GitHub meldet Konflikte mit dem Basisbranch.

# Context: application-owned interface text.
native-forked_from = Abgezweigt von

# Context: application-owned interface text.
native-up = Übergeordnet

# Context: application-owned interface text.
native-drop_to_mention = Zum Erwähnen ablegen

# Context: application-owned interface text.
native-in_home = Im persönlichen Ordner

# Context: application-owned interface text.
native-current = AKTUELL

# Context: application-owned interface text.
native-agent_options = Agentenoptionen

# Context: new-chat landing screen and local account status.
native-what_build_today = Was möchten wir heute entwickeln?

# Context: new-chat landing screen and local account status.
native-what_build_in = Was möchten wir in { $name } entwickeln?

# Context: new-chat landing screen and local account status.
native-start_conversation_shortcut = Mit Cmd/Ctrl N eine Unterhaltung starten

# Context: new-chat landing screen and local account status.
native-archived_threads = Archivierte Threads

# Context: new-chat landing screen and local account status.
native-no_matching_threads = Keine passenden Threads

# Context: new-chat landing screen and local account status.
native-try_title_project_branch = Nach Titel, Projekt oder Branch suchen

# Context: new-chat landing screen and local account status.
native-composer_placeholder = Frag einfach…

# Context: new-chat landing screen and local account status.
native-agent_default = Agentenstandard

# Context: new-chat landing screen and local account status.
native-reconnecting = Verbindung zur Engine wird wiederhergestellt…

# Context: new-chat landing screen and local account status.
native-loading_account = Konto wird geladen…

# Context: new-chat landing screen and local account status.
native-account_unavailable = Konto nicht verfügbar

# Context: new-chat landing screen and local account status.
native-reconnect_account = Diesen Computer erneut verbinden, um die gespeicherte Kontositzung zu laden.

# Context: new-chat landing screen and local account status.
native-local_workspace = Lokaler Arbeitsbereich

# Context: new-chat landing screen and local account status.
native-no_messages_archived = Keine Nachrichten in diesem archivierten Chat.

# Labels for conversation and composer keyboard commands.
native-shortcut_previous_message = Vorherige gesendete Nachricht
native-shortcut_next_message = Nächste gesendete Nachricht
native-shortcut_queue_message = Nachricht einreihen
native-shortcut_delete_line_start = Bis zum Zeilenanfang löschen
native-shortcut_delete_line_end = Bis zum Zeilenende löschen
native-shortcut_delete_word = Vorheriges Wort löschen
native-shortcut_stop_agent = Agent anhalten (zweimal drücken)
native-shortcut_show_shortcuts = Tastenkürzel
native-shortcut_sensitive_text = Vertraulichen Text ein- oder ausblenden
native-shortcut_find_in_chat = Im Chat suchen
native-shortcut_model_picker = Modellauswahl öffnen
native-shortcut_reasoning = Denkaufwand wechseln
native-shortcut_fast_mode = Schnellmodus umschalten
native-shortcut_tool_details = Werkzeugdetails ein-/ausklappen
native-shortcut_task_list = Aufgabenliste umschalten
native-shortcut_stop_background = Hintergrundaufgaben anhalten
native-shortcut_yank = Gelöschten Text einfügen
native-shortcut_yank_pop = Gelöschte Texte durchgehen
native-shortcut_stash = Entwurf zurücklegen
native-shortcut_history = Gesendete Nachrichten durchsuchen

# Context: composer add menu and plan mode toggle.
native-composer_add_to_message = Zur Nachricht hinzufügen

# Context: composer add menu and plan mode toggle.
native-composer_attach_images = Bilder anhängen

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_description = Prüft und schlägt vor, ohne Dateien zu ändern.

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_unavailable = Für diesen Agenten nicht verfügbar

# Context: composer add menu and plan mode toggle.
native-composer_plan_chip = Plan

# Context: composer add menu and plan mode toggle.
native-composer_cloud_plan_unavailable = Der Planmodus ist für Cloud-Starts nicht verfügbar. Schalten Sie ihn vor dem Start aus.

# Draft English fallback; translation pending review.
# Context: pull request watch switch that lets the chat fix failing checks, review comments and merge conflicts.
native-pr_watch_auto_fix = Auto-fix CI and reviews

# Context: the same switch once all repairs are used; turning it on grants a fresh budget.
native-pr_watch_restart_auto_fix = Restart auto-fix

# Context: CI repairs already made out of the allowed number, beside the auto-fix switch.
# $used (number): repairs made. $limit (number): repairs allowed.
native-pr_watch_repairs_used = { $used } of { $limit } used

# Context: tooltip for the auto-fix switch.
native-pr_watch_auto_fix_help = Let this chat fix failing CI, review comments and merge conflicts, up to five times per PR, committing and pushing normally. It never force-pushes, merges or replies on the PR. On by default for PRs this chat opens. Restarting grants a fresh budget after you review earlier follow-ups.

# Draft English fallback; translation pending review.
# Context: Settings > General, release channel explanation. Track changes do not downgrade local data.
native-release_channel_description = Stable receives tested releases. Preview receives early builds. Switching channels waits for a newer version; your sessions stay in place.

# Context: "What's new" card and dialog heading. Keep the product name. $version (string): release version, e.g. 0.26.1.
native-whats_new_title = Zuse { $version }

# Context: "What's new" dialog, counts of changes in the release by kind. $added, $changed, $fixed (number).
native-whats_new_summary = { $added } neu · { $changed } verbessert · { $fixed } behoben

# Context: "What's new" dialog primary button; closes it and hides the sidebar card for this version.
native-whats_new_got_it = Verstanden

# Context: "What's new" dialog footer link to the website changelog with every release.
native-whats_new_all_releases = Alle Versionen

# Context: "What's new" dialog footer button; opens this release's full notes on the website changelog.
native-whats_new_full_release = Vollständige Versionshinweise

# Context: "What's new" dialog footer, shows the next newer release.
native-whats_new_next = Weiter

# Context: "What's new" dialog footer, accessible label for the button showing the previous (older) release.
native-whats_new_previous = Zurück

# Context: "What's new" dialog, link to the rest of a release's notes. $count (number): changes not listed.
native-whats_new_more_plural =
    { $count ->
        [one] 1 weitere Änderung
       *[other] { $count } weitere Änderungen
    }

# Context: tooltip on the close button of the sidebar "What's new" card.
native-whats_new_dismiss = Ausblenden

# Context: accessible label of the sidebar "What's new" card. $version (string): release version.
native-whats_new_open = Neuerungen in Zuse { $version } öffnen

# Context: app menu item under "Check for Updates", opens the release notes dialog for this version.
native-whats_new_menu = Neuerungen





# Context: composer tray, Background work row: running subagents. $count (number).
native-background_work_agents_plural =
    { $count ->
        [one] 1 Agent
       *[other] { $count } Agenten
    }

# Context: composer tray, Background work row: running background processes. $count (number).
native-background_work_tasks_plural =
    { $count ->
        [one] 1 Aufgabe
       *[other] { $count } Aufgaben
    }

# Context: composer tray, accessible label of the Background work row while collapsed.
native-background_work_expand = Hintergrundarbeit anzeigen

# Context: composer tray, accessible label of the Background work row while expanded.
native-background_work_collapse = Hintergrundarbeit ausblenden

# Context: composer tray, accessible label of a running subagent row; opens its transcript.
native-background_work_open_agent = Agent öffnen

# Context: composer, caption under an attached context card's title (for example a pull request under review).
native-context_for_message = Kontext für diese Nachricht

# Context: Settings, Storage: line under the page title.
native-storage_description = Sieh, was Zuse auf diesem Computer speichert, und entferne, was du nicht brauchst.

# Context: Settings, Storage: heading over what Zuse keeps on disk. $size (string): total, e.g. 9.2 GB.
native-storage_used = Zuse belegt { $size }

# Context: Settings, Storage: under the heading. $size (string): free space on the disk.
native-storage_free = { $size } auf diesem Datenträger frei

# Context: Settings, Storage: under the Worktrees row.
native-storage_worktrees_detail = Ordner von Chats, die nicht archiviert sind

# Context: Settings, Storage: row for files saved from archived chats.
native-storage_archives = Archivierte Dateien

# Context: Settings, Storage: under that row.
native-storage_archives_detail = Dateien außerhalb von Git aus archivierten Chats

# Context: Settings, Storage: row for the saved starting point of each chat's latest turn.
native-storage_turns = Letzte Änderungen

# Context: Settings, Storage: under that row.
native-storage_turns_detail = Stand vor dem letzten Durchgang jedes Chats, für die Änderungsansicht

# Context: Settings, Storage: row for the conversations themselves.
native-storage_chats = Chats

# Context: Settings, Storage: under that row.
native-storage_chats_detail = Nachrichten und Chatverlauf

# Context: Settings, Storage: heading of the automatic cleanup card.
native-storage_cleanup = Automatisches Aufräumen

# Context: Settings, Storage: label of the age menu.
native-storage_limit = Große Dateien aus archivierten Chats entfernen

# Context: Settings, Storage: under the age menu's label.
native-storage_limit_detail = Der Chat, sein Code und kleine Dateien bleiben. Repository-Kopien und Datenbanken entfernst nur du selbst.

# Context: Settings, Storage: age menu, off.
native-storage_never = Nie

# Context: Settings, Storage: age menu. $count (number): days after the chat was archived.
native-storage_days_plural =
    { $count ->
        [one] Nach 1 Tag
       *[other] Nach { $count } Tagen
    }

# Context: Settings, Storage: heading over the list of archives with large files.
native-storage_large = Große Dateien in archivierten Chats

# Context: Settings, Storage: under that heading.
native-storage_large_detail = Sie kommen beim Wiederherstellen des Chats zurück, sofern du sie nicht entfernst.

# Context: Settings, Storage: shown instead of the list.
native-storage_empty = Keine großen Dateien in archivierten Chats.

# Context: Settings, Storage: title of an archive whose chat is not known.
native-storage_unknown = Unbekannter Chat

# Context: Settings, Storage: button removing every listed large file.
native-storage_remove_all = Alle entfernen

# Context: Settings, Storage: button removing one file, or an archive's files.
native-storage_remove = Entfernen

# Context: Settings, Storage: button showing more archives.
native-storage_show_more = Mehr anzeigen

# Context: Settings, Storage: dialog title. $size (string): what will be freed.
native-storage_confirm = { $size } an Dateien entfernen?

# Context: Settings, Storage: dialog text.
native-storage_confirm_body = Sie lassen sich nicht wiederherstellen. Der Chat, sein Code und kleine Dateien bleiben.

# Context: Settings, Storage: dialog warning for repository copies and databases.
native-storage_confirm_work = Hier kann Arbeit liegen, die sonst nirgends gespeichert ist.

# Context: Settings, Storage: dialog title when choosing an age limit.
native-storage_confirm_limit = Große Dateien automatisch entfernen?

# Context: Settings, Storage: dialog text. $size (string): what is removed right away.
native-storage_confirm_limit_now = { $size } werden jetzt entfernt, weitere, sobald Archive dieses Alter erreichen. Entfernte Dateien lassen sich nicht wiederherstellen. Der Chat, sein Code und kleine Dateien bleiben.

# Context: menu of Zuse's icon in the macOS menu bar or the Windows or Linux tray.
# Heading over the chats and Interns waiting for the user's answer or approval.
native-tray_needs_you = Wartet auf Sie

# Context: tray menu, heading over the chats whose agent is running.
native-tray_working = In Arbeit

# Context: tray menu, heading over the chats used last.
native-tray_recent = Zuletzt verwendet

# Context: tray menu, last row under a heading, opens Zuse. $count (number): chats left out.
native-tray_more_plural =
    { $count ->
        [one] 1 weiterer…
       *[other] { $count } weitere…
    }

# Context: tray menu, a chat that has no title yet.
native-tray_untitled_chat = Chat ohne Titel

# Context: tray menu, captures the window in front and adds it to a chat.
native-tray_capture_appshot = App-Aufnahme erstellen…

# Context: tray menu while Appshots are turned off, opens their settings.
native-tray_set_up_appshots = App-Aufnahmen einrichten…

# Context: tray menu, shows Zuse's window.
native-tray_open_zuse = { -brand-name } öffnen

# Context: notification shown once, when the last window closes and Zuse stays in the tray.
native-tray_still_running = { -brand-name } läuft weiter

# Context: text of the same notification.
native-tray_still_running_body = Ihre Agenten arbeiten weiter. Öffnen oder beenden Sie { -brand-name } über das Symbol im Infobereich.

# Context: Settings, Storage: kind of file, an application.
native-storage_app = App

# Context: Settings, Storage: kind of file.
native-storage_installer = Installationsdatei

# Context: Settings, Storage: kind of file.
native-storage_test_results = Testergebnisse

# Context: Settings, Storage: kind of file, a code library bundle.
native-storage_framework = Framework

# Context: Settings, Storage: kind of file, such as a zip.
native-storage_compressed = Komprimierte Datei

# Context: Settings, Storage: kind of folder, a Git repository.
native-storage_repository = Repository-Kopie

# Context: Settings, Storage: kind of file.
native-storage_database = Datenbank

# Context: Settings, Storage: kind of file, anything else.
native-storage_file = Datei

# Context: Settings, Storage: while sizes are read.
native-storage_measuring = Wird gemessen…

# Context: Settings, Storage: the selected computer runs an older version.
native-storage_outdated = Aktualisiere Zuse auf diesem Computer, um seinen Speicher zu sehen.

# Context: Settings, General: switch that covers sensitive text on screen.
native-hide_sensitive_text = Vertraulichen Text verbergen

# Context: Settings, General: under that switch.
native-hide_sensitive_text_detail = Verdeckt Schlüssel, Passwörter, E-Mail- und IP-Adressen sowie Geldbeträge, während du deinen Bildschirm teilst oder aufnimmst. Beim Kopieren und Senden wird weiterhin der echte Text verwendet.

# Context: tooltip of the button in the window's corner while that switch is on. It turns the switch off.
native-show_sensitive_text = Vertraulichen Text anzeigen

# Context: in the middle of a window that is covered as a whole while that switch is on, above the button that turns the switch off.
native-window_covered = Dieses Fenster ist verdeckt, solange vertraulicher Text verborgen ist.

native-compact_idle_group = Lange Chats

native-compact_idle = Lange Claude-Chats komprimieren

native-compact_idle_detail = Nach einer Pause muss Claude einen langen Chat erneut lesen. Das ist langsam und verbraucht mehr von deinem Tarif. Beim Komprimieren wird er durch eine Zusammenfassung ersetzt, was ebenfalls etwas von deinem Tarif verbraucht.

native-compact_idle_on_return = Wenn ich zurückkomme

native-compact_idle_before_expiry = Bevor der Cache abläuft

native-compact_idle_never = Nie

native-compact_idle_on_return_detail = Im Nachrichtenfeld erscheint „Komprimieren“, sobald Claude den Chat nicht mehr im Cache hat.

native-compact_idle_before_expiry_detail = Zuse komprimiert einen ruhenden Chat kurz bevor der Cache abläuft. Das ist mit einem Abo etwa eine Stunde nach dem letzten Zug und mit einem API-Schlüssel nach fünf Minuten.

native-compact_offer = Komprimieren

native-compact_confirm = Diesen Chat komprimieren?

native-compact_confirm_detail = Claude hat ihn nicht mehr im Cache und müsste ihn bei deiner nächsten Nachricht ganz neu lesen. Beim Komprimieren behält Claude nur eine Zusammenfassung, was etwas von deinem Tarif verbraucht. Deine Nachrichten bleiben hier.

native-keep_awake_group = Ruhezustand

native-keep_awake = Diesen Computer wach halten

native-keep_awake_detail = Verhindert den Ruhezustand, während ein Chat arbeitet. Der Bildschirm kann sich trotzdem ausschalten. Wenn du den Deckel schließt oder den Ruhezustand wählst, schläft der Computer trotzdem.

native-keep_awake_plugged_in = Wenn am Strom angeschlossen

native-keep_awake_always = Immer

native-keep_awake_never = Nie

native-keep_awake_for_chat = Wach gehalten für „{ $chat }“

native-keep_awake_for_chats_plural =
    { $count ->
        [one] Wach gehalten für 1 Chat
       *[other] Wach gehalten für { $count } Chats
    }

native-keep_awake_elsewhere = Wach gehalten für einen Chat in einem anderen Arbeitsbereich

native-keep_awake_on_battery = Ein Chat arbeitet, aber dieser Computer läuft im Akkubetrieb und kann in den Ruhezustand gehen.

native-keep_awake_no_login_session = Hier nicht verfügbar. Linux bietet dies nur in einer Anmeldesitzung an, und Zuse läuft ohne eine.

native-keep_awake_unsupported = Hier nicht verfügbar. Das System dieses Computers bietet es nicht an.

native-keep_awake_this_computer = Dieser Computer wird wach gehalten

native-keep_awake_computer = { $computer } wird wach gehalten

native-keep_awake_computers_plural =
    { $count ->
        [one] 1 Computer wird wach gehalten
       *[other] { $count } Computer werden wach gehalten
    }

native-keep_awake_when = Wach halten

native-keep_awake_when_detail = Kein Ruhezustand, während ein Chat arbeitet. Beim Schließen des Deckels schläft er trotzdem.

native-keep_awake_also_on_battery = Auch im Akkubetrieb

native-keep_awake_also_on_battery_detail = Bleibt auch ohne Netzteil wach. Braucht mehr Akku.

native-keep_awake_can_sleep = Dieser Computer darf jetzt schlafen

native-keep_awake_computer_can_sleep = { $computer } darf jetzt schlafen

# Context: Approval card, a short button next to "Allow once": allow it for the whole chat.
native-permission_this_chat = Dieser Chat

# Context: Approval card, a short button next to "Allow once": allow it in the whole project from now on.
native-permission_always = Immer

# Context: Approval card, tooltip of the picker; quotes the two buttons.
native-permission_scope_tip = Was „Dieser Chat“ und „Immer“ erlauben

# Context: Chat, an MCP server's view: button that agrees to what an MCP server's view asks.
native-mcp_app_allow = Erlauben

# Context: Chat, an MCP server's view: button that agrees, and to the same tool again while this view is open.
native-mcp_app_always = Hier immer erlauben

# Context: Chat, an MCP server's view: button that refuses what an MCP server's view asks.
native-mcp_app_deny = Nicht erlauben

# Context: Chat, an MCP server's view: question above the tool's arguments. $tool is the tool's name, $server the MCP server's.
native-mcp_app_run_tool = Darf diese Ansicht „{ $tool }“ auf { $server } ausführen?

# Context: Chat, an MCP server's view: question above a web address.
native-mcp_app_open_link = Diesen Link öffnen?

# Context: Chat, an MCP server's view: question above the message. $server is the MCP server's name.
native-mcp_app_send_message = Diese Nachricht von { $server } an den Chat senden?

# Context: Chat, an MCP server's view: question above a file name.
native-mcp_app_save_file = Diese Datei speichern?

# Context: Chat, an MCP server's view: button.
native-mcp_app_full_screen = Vollbild

# Context: Chat, an MCP server's view: button.
native-mcp_app_exit_full_screen = Vollbild beenden

# Context: Chat, an MCP server's view: chip: the view can no longer reach its server.
native-mcp_app_ended = Nicht live

# Context: Chat, an MCP server's view: tooltip of the chip.
native-mcp_app_ended_detail = Die Sitzung des Agenten ist beendet. Dies ist das letzte Ergebnis.

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_loading = Ansicht wird geladen…

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_waiting = Warten auf die Verbindung…

# Context: Chat, an MCP server's view: in place of the view, when the tool had no plain result.
native-mcp_app_failed = Diese Ansicht konnte nicht angezeigt werden.

# Context: Chat, an MCP server's view: above the tool's plain result.
native-mcp_app_failed_result = Diese Ansicht konnte nicht angezeigt werden. Hier ist das Ergebnis des Tools.

# Context: Chat, an MCP server's view: button that loads the view again.
native-mcp_app_retry = Erneut versuchen
# Context: Shown on an agent's question when its answer could not leave: the chat's computer is not connected. The answer is kept.
native-question_not_connected = Nicht verbunden, deine Antwort wurde nicht gesendet.

# Context: Prompt links. Notice: an opened prompt link carries no text.
native-prompt_link_no_prompt = Dieser Link enthält keinen Prompt.

# Context: Prompt links. Notice: an opened prompt link's text is over the limit.
native-prompt_link_too_long = Der Prompt im Link hat über 8.000 Zeichen.

# Context: Prompt links. Notice: every character of an opened prompt link was invisible.
native-prompt_link_only_hidden = Der Prompt im Link hat keinen sichtbaren Text.

# Context: Prompt links. Notice: an opened prompt link's repository isn't an address.
native-prompt_link_bad_repository = Das Repository im Link ist nicht lesbar.

# Context: Prompt links. Notice: the new chat for a prompt link couldn't open.
native-prompt_link_no_chat = Neuer Chat für den Link ging nicht auf.

# Context: Prompt links. Button on a message you sent: copies a link that opens Zuse with this message written.
native-prompt_link_copy = Prompt-Link kopieren

# Context: Prompt links. Notice after copying a prompt link.
native-prompt_link_copied = Prompt-Link kopiert

# Context: Prompt links. Notice after copying a prompt link of a message that also has attachments.
native-prompt_link_copied_text = Link ohne Dateien und Notizen kopiert

# Context: Prompt links. Notice: the text can't be a prompt link.
native-prompt_link_copy_too_long = Über 8.000 Zeichen, zu lang für einen Link.

# Context: Prompt links. Notice: nothing visible to put in a prompt link.
native-prompt_link_copy_empty = Es gibt keinen Text für einen Link.

# Context: Prompt links. Dialog title: a prompt from a link, shown before it becomes a draft.
native-prompt_link_review_title = Prüfe zuerst diesen Prompt

# Context: Prompt links. Dialog text under "Check this prompt first".
native-prompt_link_review_body = Er kommt aus einem Link. Nichts wird gesendet, bis du es sendest.

# Context: Prompt links. Dialog title: a prompt link opened while the new chat already has a draft.
native-prompt_link_draft_title = Du hast einen ungesendeten Entwurf

# Context: Prompt links. Dialog text under "You have an unsent draft".
native-prompt_link_draft_body = Füge den Prompt aus diesem Link darunter ein oder ersetze den Text.

# Context: Prompt links. Dialog warning. $count (number): characters removed from the prompt.
native-prompt_link_hidden_plural =
    { $count ->
        [one] 1 unsichtbares Zeichen wurde entfernt.
       *[other] { $count } unsichtbare Zeichen wurden entfernt.
    }

# Context: Prompt links. Dialog warning: the prompt has long web addresses.
native-prompt_link_addresses = Das Nachrichtenfeld kürzt Webadressen. Hier stehen sie vollständig.

# Context: Prompt links. Dialog button: put the prompt below the draft.
native-prompt_link_add = Zum Entwurf hinzufügen

# Context: Prompt links. Dialog button: put the prompt in place of the draft's text.
native-prompt_link_replace = Text ersetzen

# Context: Prompt links. Dialog button: write the prompt into a new chat.
native-prompt_link_use = Prompt verwenden

# Context: Prompt links. Notice. $name (text): the agent or model a prompt link asked for.
native-prompt_link_unavailable = { $name } nicht verfügbar, Standard aktiv

# Context: Settings, Voice: page subtitle.
native-dictation_about = Sprechen statt tippen.

# Context: Settings, Voice: label of the choice of who turns speech into text.
native-dictation_listener = Transkribieren mit

# Context: A choice under "Transcribe with": the speech recognition built into macOS.
native-dictation_system = Apple-Spracherkennung

# Context: Under "Apple speech recognition".
native-dictation_system_note = Audio bleibt auf diesem Mac.

# Context: A choice under "Transcribe with": Zuse’s own speech model.
native-dictation_local = Dieser Computer

# Context: Under "This computer".
native-dictation_local_note = Schnell, 14 Sprachen. Audio bleibt auf diesem Computer.

# Context: A choice under "Transcribe with": a slower speech model that knows about 100 languages.
native-dictation_multilingual = Dieser Computer, mehr Sprachen

# Context: Under "This computer, more languages".
native-dictation_multilingual_note = Langsamer, etwa 100 Sprachen. Audio bleibt auf diesem Computer.

# Context: Under the choice "Codex".
native-dictation_codex_note = Sendet Audio mit deiner Codex-Anmeldung an OpenAI.

# Context: Settings, Voice: Codex was chosen but nobody is signed in to it on this computer.
native-dictation_codex_missing = Melde dich unter „Agents“ bei Codex an, um es zu nutzen.

# Context: Settings, Voice: row about the downloaded speech model.
native-dictation_model = Sprachmodell

# Context: Settings, Voice: how large the downloaded speech model is.
native-dictation_model_size = { $size } auf diesem Computer

# Context: Settings, Voice: the speech model has to be downloaded before dictating.
native-dictation_model_missing = Einmal nötig. Danach geht es offline.

# Context: Card above the microphone before the first dictation.
native-dictation_setup_title = Auf diesem Computer diktieren

# Context: Card above the microphone before the first dictation.
native-dictation_setup_body = Läuft nach einem Download offline. Was du sagst, bleibt auf diesem Computer.

# Context: Button that downloads the speech model.
native-dictation_download = { $size } laden

# Context: Button that lets macOS download its own speech model.
native-dictation_download_system = Laden

# Context: Button that opens the other ways to dictate in Settings.
native-dictation_other = Andere Optionen

# Context: While the speech model downloads.
native-dictation_downloading = Sprachmodell wird geladen

# Context: While macOS downloads its own speech model and gives no size.
native-dictation_downloading_note = Das kann einige Minuten dauern.

# Context: How much of the speech model has arrived, such as "120 MB of 335 MB".
native-dictation_progress = { $received } von { $total }

# Context: The download arrived and its checksum is compared.
native-dictation_checking = Download wird geprüft…

# Context: Heading of the card above the microphone once the speech model is there.
native-dictation_ready_title = Bereit zum Diktieren

# Context: The speech model is ready and the card above the microphone is still open.
native-dictation_ready = Drücke auf das Mikrofon und sprich.

# Context: The card above the microphone when the person had turned dictation off.
native-dictation_off = Diktieren ist aus

# Context: Under "Dictation is off".
native-dictation_off_body = Schalte es ein, um zu sprechen statt zu tippen.

# Context: Button that turns dictation on again.
native-dictation_turn_on = Einschalten

# Context: Heading of the card above the microphone when the speech model could not be downloaded.
native-dictation_failed_title = Der Download wurde nicht fertig

# Context: The speech model download failed.
native-dictation_problem_connection = Prüfe deine Verbindung und versuche es erneut.

# Context: The speech model download failed.
native-dictation_problem_disk = Auf diesem Laufwerk ist nicht genug Platz.

# Context: The speech model download failed its checksum.
native-dictation_problem_checksum = Die Datei kam beschädigt an. Lade sie erneut.

# Context: The speech model download failed.
native-dictation_problem_other = Das Sprachmodell konnte nicht gespeichert werden. Versuche es erneut.

# Context: Heading of the card above the microphone on a computer that can't run the speech model.
native-dictation_none_title = Mit Codex diktieren

# Context: Nothing on this computer can turn speech into text.
native-dictation_none = Dieser Computer kann das Sprachmodell nicht ausführen. Melde dich stattdessen unter „Agents“ bei Codex an.

# Context: Heading of the card above the microphone when this computer's Zuse is too old.
native-dictation_outdated_title = Zuse braucht ein Update

# Context: The app is newer than the Zuse running on this computer.
native-dictation_outdated = Aktualisiere Zuse auf diesem Computer, um ohne Konto zu diktieren.

# Context: Settings, Voice: how the microphone in the message box works.
native-dictation_how = Drücke auf das Mikrofon im Nachrichtenfeld und sprich. Drücke noch einmal, um den Text einzufügen, oder halte es beim Sprechen gedrückt.

# Context: Settings, Voice: below the name of the dictation shortcut.
native-dictation_shortcut = Zum Starten und Stoppen drücken oder beim Sprechen gedrückt halten.

# Context: Settings, Voice: title above the person's own list of words.
native-dictation_words = Deine Wörter

# Context: Settings, Voice: what the list of words is for.
native-dictation_words_about = Namen und Begriffe, die beim Diktieren stimmen sollen. Gleich klingende Wörter werden auch korrigiert.

# Context: Settings, Voice: placeholder for a new word. Tokio is a programming library; keep it.
native-dictation_word_write = Wort hinzufügen, zum Beispiel Tokio

# Context: Settings, Voice: placeholder for what dictation writes instead of the word.
native-dictation_word_heard = Gehört als (optional)

# Context: Settings, Voice: label of the button that removes a word from the list.
native-dictation_word_remove = { $word } entfernen

# Context: Stands in for the computer’s name, in the middle of a sentence.
native-dictation_your_computer = dein Computer

# Context: Web, Settings, Voice: where dictated audio goes.
native-dictation_web_note = Audio geht nur an { $computer }.

# Context: Web, Settings, Voice: under the choice named after the computer.
native-dictation_web_local_note = Schnell, 14 Sprachen. Audio geht nur an { $computer }.

# Context: Web: a slower speech model on the named computer.
native-dictation_web_multilingual = { $computer }, mehr Sprachen

# Context: Web, Settings, Voice: under the slower model.
native-dictation_web_multilingual_note = Langsamer, etwa 100 Sprachen. Audio geht nur an { $computer }.

# Context: Web, Settings, Voice: under the choice "Codex".
native-dictation_web_codex_note = { $computer } sendet Audio mit der dortigen Codex-Anmeldung an OpenAI.

# Context: Web: title of the card above the microphone before the first dictation.
native-dictation_web_setup_title = Mit { $computer } diktieren

# Context: Web: card above the microphone before the first dictation.
native-dictation_web_setup = Läuft nach einem Download offline. Audio geht nur an { $computer }.

# Context: Web: the speech model is ready and the card above the microphone is still open.
native-dictation_web_ready = Wähle das Mikrofon und sprich.

# Context: Web: the browser app is newer than the Zuse on the computer.
native-dictation_web_outdated = Aktualisiere Zuse auf { $computer }, um hier zu diktieren.

# Context: Web: nothing on the computer can turn speech into text.
native-dictation_web_none = { $computer } kann das Sprachmodell nicht ausführen. Mit Codex kannst du diktieren, sobald es dort angemeldet ist.

# Context: Web, Settings, Voice: how large the downloaded speech model is.
native-dictation_web_model_size = { $size } auf { $computer }

# Context: Web, Settings, Voice: how the microphone works.
native-dictation_web_how = Wähle das Mikrofon im Nachrichtenfeld und sprich. Wähle es erneut, um den Text in deine Nachricht einzufügen.

# Context: The microphone button at rest.
native-dictation_start = Diktieren

# Context: Web: the browser opens the microphone.
native-dictation_web_opening = Mikrofon wird geöffnet…

# Context: The microphone button while listening.
native-dictation_stop = Stoppen und Text einfügen

# Context: Web: the microphone button while the computer transcribes.
native-dictation_web_cancel = Wird transkribiert. Zum Abbrechen auswählen.

# Context: Web: the recording had no words.
native-dictation_web_no_speech = Keine Sprache gehört.

# Context: Web: the person or browser refused the microphone.
native-dictation_web_denied = Erlaube dieser Website im Browser das Mikrofon und versuche es erneut.

# Context: Web: the device has no microphone.
native-dictation_web_no_microphone = Kein Mikrofon gefunden.

# Context: Web: the microphone could not be opened.
native-dictation_web_microphone_failed = Das Mikrofon ließ sich nicht öffnen. Versuche es erneut.

# Context: Web: the page was opened over plain HTTP.
native-dictation_web_insecure = Dein Browser gibt das Mikrofon nur über HTTPS oder auf dem Computer selbst frei.

# Context: Web: the transcription failed without a reason.
native-dictation_web_failed = Das Diktat hat nicht funktioniert. Deine Nachricht ist unverändert.

# Context: Settings switch: underline misspelled words in the message composer.
native-spelling_check = Rechtschreibung prüfen

# Context: Settings: what the spelling switch does on desktop.
native-spelling_check_detail = Unterstreicht falsch geschriebene englische Wörter in deiner Nachricht. Ein Rechtsklick zeigt Vorschläge. Code, Pfade und Befehle bleiben unberührt.

# Context: Settings switch: fix typos while typing.
native-spelling_auto_correct = Autokorrektur

# Context: Settings: what the auto-correct switch does on desktop.
native-spelling_auto_correct_detail = Korrigiert häufige englische Tippfehler, sobald du ein Wort beendest. Rückgängig stellt deine Eingabe wieder her.

# Context: Settings: the person's own dictionary.
native-spelling_words = Hinzugefügte Wörter

# Context: Settings: what being in the person's own dictionary means.
native-spelling_words_detail = Werden nie unterstrichen oder korrigiert.

# Context: Right-click menu of a misspelled word: accept it from now on.
native-spelling_add_word = Zum Wörterbuch hinzufügen

# Context: Right-click menu of a misspelled word nothing is close to.
native-spelling_no_suggestions = Keine Vorschläge

# Context: Web settings: the browser itself checks the spelling.
native-spelling_check_web_detail = Lässt deinen Browser falsch geschriebene Wörter in deiner Nachricht unterstreichen.

# Context: Web settings: the browser or touch keyboard itself corrects.
native-spelling_auto_correct_web_detail = Lässt deinen Browser oder deine Tastatur Tippfehler in deiner Nachricht korrigieren.

# Context: Settings, before the dictionary is downloaded: what spelling does and that it needs a download, offered by the button beside it.
native-spelling_install_detail = Unterstreicht falsch geschriebene englische Wörter und korrigiert Tippfehler in deinen Nachrichten. Dafür wird ein Wörterbuch benötigt. Nachrichten werden auf diesem Computer geprüft.

# Context: Settings: the spelling dictionary is being downloaded.
native-spelling_downloading = Wörterbuch wird geladen…

# Context: Settings: saving the downloaded spelling dictionary failed.
native-spelling_download_failed = Das Wörterbuch konnte nicht gespeichert werden. Versuche es erneut.

# Context: Settings: the downloaded dictionary, with a button to remove it.
native-spelling_dictionary = Englisches Wörterbuch

# Context: Settings: the space the dictionary takes, such as 1 MB, and where checking happens.
native-spelling_dictionary_detail = Belegt { $size }. Deine Nachrichten werden auf diesem Computer geprüft.
