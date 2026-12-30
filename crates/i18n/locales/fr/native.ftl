# Rust app additions. Draft translations; native-speaker screen review is pending.

# Context: application-owned interface text; do not translate paths or product names.
native-about_zuse = À propos de { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-app_updates = Mises à jour de l’application

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests = Demandes de fusion

# Context: application-owned interface text; do not translate paths or product names.
native-all_pull_requests = Toutes les demandes de fusion

# Context: application-owned interface text; do not translate paths or product names.
native-open_repository = Ouvrir le dépôt

# Context: application-owned interface text; do not translate paths or product names.
native-this_device = Cet appareil

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_pull_requests = Actualiser les demandes de fusion

# Context: application-owned interface text; do not translate paths or product names.
native-pull_requests_to_show = Demandes de fusion à afficher

# Context: application-owned interface text; do not translate paths or product names.
native-loading_pull_requests = Chargement des demandes de fusion

# Context: application-owned interface text; do not translate paths or product names.
native-clear_search = Effacer la recherche

# Context: application-owned interface text; do not translate paths or product names.
native-add_comment = Ajouter un commentaire

# Context: application-owned interface text; do not translate paths or product names.
native-posting_comment = Publication du commentaire

# Context: application-owned interface text; do not translate paths or product names.
native-choose_folder = Choisir un dossier…

# Context: application-owned interface text; do not translate paths or product names.
native-no_repository_selected = Aucun dépôt sélectionné

# Context: application-owned interface text; do not translate paths or product names.
native-loading_history = Chargement de l’historique…

# Context: application-owned interface text; do not translate paths or product names.
native-finding_a_checkout = Recherche d’une copie de travail…

# Context: application-owned interface text; do not translate paths or product names.
native-add_project_on_this_device = Ajouter un projet sur cet appareil

# Context: application-owned interface text; do not translate paths or product names.
native-set_up_dictation = Configurer la dictée

# Context: application-owned interface text; do not translate paths or product names.
native-none = Aucun

# Context: application-owned interface text; do not translate paths or product names.
native-settings_sections = Rubriques des paramètres

# Context: application-owned interface text; do not translate paths or product names.
native-drop_here_to_unpin = Déposer ici pour détacher

# Context: application-owned interface text; do not translate paths or product names.
native-later = Plus tard

# Context: application-owned interface text; do not translate paths or product names.
native-start_fresh = Repartir de zéro

# Context: application-owned interface text; do not translate paths or product names.
native-fork_chat = Créer une branche de la discussion

# Context: transcript, tooltip of the pencil under a message you sent: the chat goes back to before it, and its text returns to the message box.
native-edit_from_here = Modifier à partir d’ici

# Context: dialog title before going back to an earlier message.
native-rewind_title = Modifier à partir d’ici ?

# Context: same dialog.
native-rewind_body = La discussion et son agent reviennent juste avant ce message. Vous pouvez annuler tant que vous n’envoyez rien de nouveau.

# Context: same dialog, when the agent is working.
native-rewind_stops_work = L’agent travaille encore. Il va s’arrêter.

# Context: same dialog, heading of a list of files. $count (number).
native-rewind_files_changed_plural =
    { $count ->
        [one] 1 fichier modifié depuis
       *[other] { $count } fichiers modifiés depuis
    }

# Context: same dialog, last line of that list. $count (number): files not named.
native-rewind_more_files_plural =
    { $count ->
        [one] et 1 autre
       *[other] et { $count } autres
    }

# Context: same dialog, under the list of files.
native-rewind_files_note = Les rétablir annule aussi vos propres modifications. Les commits, les pushs et tout ce qui est hors de ce dossier restent.

# Context: same dialog, button: go back and leave the files as they are now.
native-rewind_keep_files = Garder les fichiers

# Context: same dialog, button: go back and return the files to how they were before the message.
native-rewind_put_back = Rétablir les fichiers

# Context: same dialog, button when files stay as they are.
native-rewind_go_back = Revenir en arrière

# Context: same dialog, why files can't be put back.
native-rewind_files_no_worktree = Vos fichiers restent tels quels. Zuse ne peut les rétablir que dans un worktree.

# Context: same dialog, why files can't be put back.
native-rewind_files_shared = Vos fichiers restent tels quels, car une autre discussion utilise ce worktree.

# Context: same dialog, why files can't be put back. A Git merge or rebase stopped at conflicts.
native-rewind_files_conflicts = Vos fichiers restent tels quels, car un merge ou un rebase n’est pas terminé.

# Context: same dialog, why files can't be put back.
native-rewind_files_no_copy = Vos fichiers restent tels quels. Zuse n’en a pas de copie d’avant ce message.

# Context: composer tray, next to Undo. $count (number): sent messages removed from the chat.
native-rewind_went_back_plural =
    { $count ->
        [one] Retour de 1 message en arrière
       *[other] Retour de { $count } messages en arrière
    }

# Context: composer tray, after "Went back 1 message": the files were put back as well.
native-rewind_files_too = Les fichiers ont aussi été rétablis

# Context: notice after going back or undoing it. $names (string): file paths.
native-rewind_files_left = Laissés tels quels : { $names }

# Context: notice when an agent chat could not go back to an earlier message. $error (string): why.
native-rewind_failed = Impossible de revenir en arrière : { $error }

# Context: notice when going back could not be undone. $error (string): why.
native-rewind_undo_failed = Impossible d’annuler : { $error }

# Context: application-owned interface text; do not translate paths or product names.
native-preview_generated_image = Aperçu de l’image générée

# Context: application-owned interface text; do not translate paths or product names.
native-loading_generated_image = Chargement de l’image générée…

# Context: application-owned interface text; do not translate paths or product names.
native-generated_image_unavailable = Image générée indisponible

# Context: application-owned interface text; do not translate paths or product names.
native-loading_saved_conversation = Chargement de la conversation enregistrée…

# Context: application-owned interface text; do not translate paths or product names.
native-notice = Information

# Context: application-owned interface text; do not translate paths or product names.
native-voice_unavailable = Voix indisponible

# Context: application-owned interface text; do not translate paths or product names.
native-type_on_device = Saisir sur l’appareil…

# Context: application-owned interface text; do not translate paths or product names.
native-checking_this_host = Vérification de cet hôte…

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agents_to_control_devices = Autoriser les agents à contrôler les appareils

# Context: application-owned interface text; do not translate paths or product names.
native-allow_agent_control = Autoriser le contrôle par les agents

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_device = Préparation de l’appareil…

# Context: application-owned interface text; do not translate paths or product names.
native-pull_request_sections = Rubriques de la demande de fusion

# Context: application-owned interface text; do not translate paths or product names.
native-open_review_comment_on_github = Ouvrir le commentaire de revue sur GitHub

# Context: application-owned interface text; do not translate paths or product names.
native-or_enter_a_website_address = Ou saisir une adresse de site

# Context: application-owned interface text; do not translate paths or product names.
native-enter_a_website_address = Saisir une adresse de site

# Context: application-owned interface text; do not translate paths or product names.
native-go_to_address = Ouvrir l’adresse

# Context: application-owned interface text; do not translate paths or product names.
native-opens_in_your_default_browser = S’ouvre dans votre navigateur par défaut

# Context: application-owned interface text; do not translate paths or product names.
native-unarchive_thread = Restaurer le fil

# Context: application-owned interface text; do not translate paths or product names.
native-loading_permissions = Chargement des autorisations…

# Context: application-owned interface text; do not translate paths or product names.
native-deny_this_action = Refuser cette action

# Context: application-owned interface text; do not translate paths or product names.
native-allow_for_this_chat = Autoriser pour cette discussion

# Context: application-owned interface text; do not translate paths or product names.
native-always_allow_in_this_project = Toujours autoriser dans ce projet

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules = Règles d’autorisation enregistrées…

# Context: application-owned interface text; do not translate paths or product names.
native-saved_permission_rules_c6bd67ad = Règles d’autorisation enregistrées

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_chat_choices = Actualiser les choix de discussion enregistrés

# Context: application-owned interface text; do not translate paths or product names.
native-dictation = Dictée

# Context: application-owned interface text; do not translate paths or product names.
native-microphone = Microphone

# Context: application-owned interface text; do not translate paths or product names.
native-shortcut = Raccourci

# Context: application-owned interface text; do not translate paths or product names.
native-voice = Voix

# Context: application-owned interface text; do not translate paths or product names.
native-fuzzy_workspace_file_results = Résultats de recherche approximative des fichiers

# Context: application-owned interface text; do not translate paths or product names.
native-showing_the_first_200_matches = Affichage des 200 premiers résultats

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_file_tree = Arborescence de l’espace de travail

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_files = Fichiers de l’espace de travail

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_now = Actualiser maintenant

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_workspace_files_now = Actualiser les fichiers maintenant

# Context: application-owned interface text; do not translate paths or product names.
native-keep_open = Garder ouvert

# Context: application-owned interface text; do not translate paths or product names.
native-keep_editing = Continuer à modifier

# Context: application-owned interface text; do not translate paths or product names.
native-reload_from_disk = Recharger depuis le disque

# Context: application-owned interface text; do not translate paths or product names.
native-discard_reload = Abandonner et recharger

# Context: application-owned interface text; do not translate paths or product names.
native-open_links_in_zuse = Ouvrir les liens dans { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-conversation_width = Largeur de conversation

# Context: application-owned interface text; do not translate paths or product names.
native-background_zoom = Zoom de l’arrière-plan

# Context: application-owned interface text; do not translate paths or product names.
native-apply = Appliquer

# Context: application-owned interface text; do not translate paths or product names.
native-close_background_adjustment = Fermer le réglage de l’arrière-plan

# Context: application-owned interface text; do not translate paths or product names.
native-imported = Importé

# Context: application-owned interface text; do not translate paths or product names.
native-linked = Lié

# Context: application-owned interface text; do not translate paths or product names.
native-accent_color = Couleur d’accentuation

# Context: application-owned interface text; do not translate paths or product names.
native-match_wallpaper_colors = Harmoniser avec le fond d’écran

# Context: application-owned interface text; do not translate paths or product names.
native-glass = Verre

# Context: application-owned interface text; do not translate paths or product names.
native-new_thread_background = Arrière-plan des nouveaux fils

# Context: application-owned interface text; do not translate paths or product names.
native-wallpaper_folder = Dossier de fonds d’écran

# Context: application-owned interface text; do not translate paths or product names.
native-background_effect = Effet d’arrière-plan

# Context: application-owned interface text; do not translate paths or product names.
native-check_permissions_again = Revérifier les autorisations

# Context: application-owned interface text; do not translate paths or product names.
native-appshots = Captures d’applications

# Context: application-owned interface text; do not translate paths or product names.
native-capture = Capturer

# Context: application-owned interface text; do not translate paths or product names.
native-rename_device = Renommer l’appareil

# Context: application-owned interface text; do not translate paths or product names.
native-other_devices = Autres appareils

# Context: application-owned interface text; do not translate paths or product names.
native-autosave = Enregistrement automatique

# Context: application-owned interface text; do not translate paths or product names.
native-autosave_delay = Délai d’enregistrement automatique

# Context: application-owned interface text; do not translate paths or product names.
native-show_hidden_and_ignored_files = Afficher les fichiers masqués et ignorés

# Context: application-owned interface text; do not translate paths or product names.
native-session_sounds = Sons de session

# Context: application-owned interface text; do not translate paths or product names.
native-task_completed = Tâche terminée

# Context: application-owned interface text; do not translate paths or product names.
native-input_required = Saisie requise

# Context: application-owned interface text; do not translate paths or product names.
native-errors_and_disconnections = Erreurs et déconnexions

# Context: application-owned interface text; do not translate paths or product names.
native-desktop_notifications = Notifications de bureau

# Context: application-owned interface text; do not translate paths or product names.
native-agent_updates = Mises à jour des agents

# Context: application-owned interface text; do not translate paths or product names.
native-only_when_in_the_background = Uniquement en arrière-plan

# Context: application-owned interface text; do not translate paths or product names.
native-relay = Relais

# Context: application-owned interface text; do not translate paths or product names.
native-start_when_zuse_opens = Démarrer à l’ouverture de { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_when_zuse_opens = Démarrer le relais à l’ouverture de { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-relay_url = URL du relais

# Context: application-owned interface text; do not translate paths or product names.
native-host_credential = Identifiant de l’hôte

# Context: application-owned interface text; do not translate paths or product names.
native-thread_naming = Nommage des fils

# Context: Git panel: button beside a wand; a model writes the commit message, or the pull request's title and description.
native-git_write = Écrire

# Context: Git panel: tooltip of the button that writes a commit message from the staged changes.
native-git_write_commit = Écrire un message à partir des modifications indexées

# Context: Git panel: the same button when nothing is staged.
native-git_write_stage_first = Indexez des modifications pour écrire un message

# Context: Git panel, Create pull request: tooltip of the button that writes both fields.
native-git_write_pull_request = Écrire le titre et la description

# Context: Git panel: written text took the place of what the person had typed. Followed by an Undo button.
native-git_write_replaced = Votre texte a été remplacé.

# Context: Git panel: the reply could not be used.
native-git_write_failed = Le texte n’a pas pu être lu. Réessayez.

# Context: Git panel: no text came in time.
native-git_write_timed_out = L’écriture a pris trop de temps. Réessayez.

# Context: Git panel, number of changed files. $count (number).
native-git_changes_plural =
    { $count ->
        [one] 1 modification
       *[other] { $count } modifications
    }

# Context: Git panel, how many of the changed files are staged. $count (string).
native-git_staged = { $count } dans l’index

# Context: Git panel, button that commits the staged files. $count (number).
native-git_commit_files_plural =
    { $count ->
        [one] Commiter 1 fichier
       *[other] Commiter { $count } fichiers
    }

# Context: Create pull request, the base branch field while it is empty.
native-git_default_branch = Branche par défaut

# Context: Create pull request, the button that opens it.
native-git_create = Créer

# Context: Create pull request, link that shows a field for another base repository.
native-git_other_repository = Autre dépôt…

# Context: Diff tab, title when a branch has no changes. $base (string): branch it is compared with.
native-diff_nothing_new = Rien de nouveau par rapport à { $base }

# Context: Diff tab, title when the branch itself is the base and has no changes. $base (string).
native-diff_nothing_new_on = Rien de nouveau sur { $base }

# Context: Diff tab, line under the title when there are no changes.
native-diff_nothing_new_hint = Les modifications et les commits s’affichent ici.

# Context: Diff tab, title when the working tree is clean.
native-diff_all_committed = Tout est commité

# Context: Diff tab, title when the latest turn changed no files.
native-diff_nothing_this_turn = Aucune modification pendant ce tour

# Context: Diff tab, button under an empty view.
native-diff_show_branch = Afficher les modifications de la branche

# Context: Settings, General: heading for the short text Zuse writes itself.
native-writing = Écriture

# Context: Settings, General: the model that writes short text.
native-writing_model = Modèle d’écriture

# Context: Settings, General: under "Writing model".
native-writing_model_description = Nomme les fils et écrit les messages de commit et les pull requests. Par défaut, l’agent de chaque fil s’en charge avec un petit modèle.

# Context: Settings, General: the person's own instructions for written commit messages and pull requests.
native-git_instructions = Instructions pour les commits et pull requests

# Context: Settings, General: under "Commit and pull request instructions".
native-git_instructions_description = Suivies chaque fois que Zuse écrit un message de commit ou une pull request sur cet ordinateur.

# Context: Settings, General: example instructions in the empty field.
native-git_instructions_placeholder = Par exemple : utiliser Conventional Commits et garder des descriptions courtes.

# Context: application-owned interface text; do not translate paths or product names.
native-refresh_saved_naming_choice = Actualiser le choix de nommage

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_folder = Utiliser ce dossier

# Context: application-owned interface text; do not translate paths or product names.
native-use_the_default_worktree_location = Utiliser l’emplacement par défaut des worktrees

# Context: application-owned interface text; do not translate paths or product names.
native-choose_worktree_folder = Choisir le dossier des worktrees

# Context: application-owned interface text; do not translate paths or product names.
native-custom_worktree_location = Emplacement personnalisé des worktrees

# Context: application-owned interface text; do not translate paths or product names.
native-retry_loading_accounts = Réessayer de charger les comptes

# Context: application-owned interface text; do not translate paths or product names.
native-delete_cloud_chat = Supprimer la discussion cloud ?

# Context: application-owned interface text; do not translate paths or product names.
native-copy_install_command = Copier la commande d’installation

# Context: application-owned interface text; do not translate paths or product names.
native-retry_updates = Réessayer les mises à jour

# Context: application-owned interface text; do not translate paths or product names.
native-hosted_plugins = Plugins hébergés

# Context: application-owned interface text; do not translate paths or product names.
native-send_messages_with = Envoyer les messages avec

# Context: application-owned interface text; do not translate paths or product names.
native-compact_mode = Mode compact

# Context: application-owned interface text; do not translate paths or product names.
native-compact_model_picker = Sélecteur de modèle compact

# Context: application-owned interface text; do not translate paths or product names.
native-stop_agent_with_escape = Arrêter l’agent avec Échap

# Context: application-owned interface text; do not translate paths or product names.
native-stop_active_agent_with_escape = Arrêter l’agent actif avec Échap

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer = Orientation directe

# Context: application-owned interface text; do not translate paths or product names.
native-direct_steer_description = Entrée envoie immédiatement à un agent en cours. Alt+Entrée met toujours en file d’attente.

# Context: application-owned interface text; do not translate paths or product names.
native-steer_message = Orienter avec ce message

# Context: application-owned interface text; do not translate paths or product names.
native-press_esc_again_to_clear = Appuyez à nouveau sur Échap pour effacer

# Context: application-owned interface text; do not translate paths or product names.
native-draft_stashed = Brouillon mis de côté

# Context: application-owned interface text; do not translate paths or product names.
native-stashed_drafts = Brouillons mis de côté

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_stashed = Rien n’a encore été mis de côté

# Context: application-owned interface text; do not translate paths or product names.
native-search_sent_messages = Rechercher dans les messages envoyés…

# Context: application-owned interface text; do not translate paths or product names.
native-sent_messages = Messages envoyés

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_messages = Aucun message correspondant

# Context: application-owned interface text; do not translate paths or product names.
native-nothing_to_search = Aucun message envoyé pour l’instant

# Context: application-owned interface text; do not translate paths or product names.
native-remove_attachments_before_stashing = Retirez les pièces jointes avant de mettre ce brouillon de côté.

# Context: application-owned interface text; do not translate paths or product names.
native-emoji = Emoji

# Context: application-owned interface text; do not translate paths or product names.
native-open_pull_requests_in = Ouvrir les demandes de fusion dans

# Context: application-owned interface text; do not translate paths or product names.
native-move_chats_and_settings_from_electron = Transférer les discussions et paramètres depuis Electron

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron = Importer depuis Electron

# Context: application-owned interface text; do not translate paths or product names.
native-import_from_electron_f24edf6b = Importer depuis Electron…

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_sync = Synchronisation de l’espace de travail

# Context: application-owned interface text; do not translate paths or product names.
native-delete_action = Supprimer l’action

# Context: application-owned interface text; do not translate paths or product names.
native-drop_sessions_here = Déposer les sessions ici

# Context: application-owned interface text; do not translate paths or product names.
native-switching = Changement en cours…

# Context: application-owned interface text; do not translate paths or product names.
native-new_side_chat = Nouvelle discussion secondaire

# Context: application-owned interface text; do not translate paths or product names.
native-add_action = Ajouter une action

# Context: application-owned interface text; do not translate paths or product names.

# Context: application-owned interface text; do not translate paths or product names.
native-open_voice = Ouvrir la voix

# Context: application-owned interface text; do not translate paths or product names.
native-end_voice = Terminer la voix

# Context: application-owned interface text; do not translate paths or product names.
native-create_private_github_repository = Créer un dépôt GitHub privé

# Context: application-owned interface text; do not translate paths or product names.
native-clone_from_url = Cloner depuis une URL

# Context: application-owned interface text; do not translate paths or product names.
native-load_more_repositories = Charger plus de dépôts

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspace_details = Détails de l’espace de travail cloud

# Context: application-owned interface text; do not translate paths or product names.
native-pause_workspace = Suspendre l’espace de travail

# Context: application-owned interface text; do not translate paths or product names.
native-copy_local_sync_folder = Copier le dossier de synchronisation local

# Context: application-owned interface text; do not translate paths or product names.
native-retry_sync = Réessayer la synchronisation

# Context: application-owned interface text; do not translate paths or product names.
native-view_options = Options d’affichage

# Context: application-owned interface text; do not translate paths or product names.
native-create_section = Créer une section

# Context: application-owned interface text; do not translate paths or product names.
native-clear_project_filter = Effacer le filtre de projet

# Context: application-owned interface text; do not translate paths or product names.
native-filter_by_project = Filtrer par projet

# Context: application-owned interface text; do not translate paths or product names.
native-loading_locations = Chargement des emplacements…

# Context: application-owned interface text; do not translate paths or product names.
native-cleaning_up_local_files = Nettoyage des fichiers locaux…

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_project = Ouvrir un projet

# Context: application-owned interface text; do not translate paths or product names.
native-open_folder = Ouvrir le dossier

# Context: application-owned interface text; do not translate paths or product names.
native-open_terminal = Ouvrir le terminal

# Context: application-owned interface text; do not translate paths or product names.
native-loading_files = Chargement des fichiers…

# Context: application-owned interface text; do not translate paths or product names.
native-open_visual = Ouvrir le visuel

# Context: application-owned interface text; do not translate paths or product names.
native-reopen_visual = Rouvrir le visuel

# Context: application-owned interface text; do not translate paths or product names.
native-opening_visual = Ouverture du visuel…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_group = Groupe interactif

# Context: application-owned interface text; do not translate paths or product names.
native-visual_tabs = Onglets des visuels

# Context: application-owned interface text; do not translate paths or product names.
native-unsupported_visual_element = Élément visuel non pris en charge

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_canvas = Préparation du canevas…

# Context: application-owned interface text; do not translate paths or product names.
native-interactive_canvas = Canevas interactif

# Context: application-owned interface text; do not translate paths or product names.
native-end_call = Terminer l’appel

# Context: application-owned interface text; do not translate paths or product names.
native-resize_sidebar = Redimensionner la barre latérale

# Context: application-owned interface text; do not translate paths or product names.
native-managed_by_this_computer = Géré par cet ordinateur

# Context: application-owned interface text; do not translate paths or product names.
native-browse_folders = Parcourir les dossiers

# Context: application-owned interface text; do not translate paths or product names.
native-use_default = Utiliser la valeur par défaut

# Context: application-owned interface text; do not translate paths or product names.
native-loading_folders = Chargement des dossiers…

# Context: application-owned interface text; do not translate paths or product names.
native-no_subfolders = Aucun sous-dossier

# Context: application-owned interface text; do not translate paths or product names.
native-enlarge_image = Agrandir l’image

# Context: application-owned interface text; do not translate paths or product names.
native-preparing_preview = Préparation de l’aperçu…

# Context: application-owned interface text; do not translate paths or product names.
native-could_not_render_this_preview = Impossible d’afficher cet aperçu.

# Context: application-owned interface text; do not translate paths or product names.
native-load_preview = Charger l’aperçu

# Context: application-owned interface text; do not translate paths or product names.
native-image_preview = Aperçu de l’image

# Context: application-owned interface text; do not translate paths or product names.
native-review_interrupted_tools = Examiner les outils interrompus

# Context: application-owned interface text; do not translate paths or product names.
native-copy_full_input = Copier toute l’entrée

# Context: application-owned interface text; do not translate paths or product names.
native-authorize_retry_after_inspection = Autoriser une nouvelle tentative après vérification

# Context: application-owned interface text; do not translate paths or product names.
native-save_inspected_outcome = Enregistrer le résultat vérifié

# Context: application-owned interface text; do not translate paths or product names.
native-copy_page = Copier la page

# Context: application-owned interface text; do not translate paths or product names.
native-loading_tool_details = Chargement des détails de l’outil…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_read = Réessayer la lecture

# Context: application-owned interface text; do not translate paths or product names.
native-continue_in_browser = Continuer dans le navigateur

# Context: application-owned interface text; do not translate paths or product names.
native-built_in = Intégré

# Context: application-owned interface text; do not translate paths or product names.
native-agent_actions = Actions des agents

# Context: application-owned interface text; do not translate paths or product names.
native-open_in_workspace = Ouvrir dans l’espace de travail

# Context: application-owned interface text; do not translate paths or product names.
native-web_preview = Aperçu web

# Context: application-owned interface text; do not translate paths or product names.
native-loading_page = Chargement de la page…

# Context: application-owned interface text; do not translate paths or product names.
native-delete_permanently = Supprimer définitivement

# Context: application-owned interface text; do not translate paths or product names.
native-saved_chats = Discussions enregistrées

# Context: application-owned interface text; do not translate paths or product names.
native-no_threads_in_this_project = Aucun fil dans ce projet

# Context: application-owned interface text; do not translate paths or product names.
native-context_window_usage = Utilisation de la fenêtre de contexte

# Context: application-owned interface text; do not translate paths or product names.
native-context = Contexte

# Context: application-owned interface text; do not translate paths or product names.
native-window_used = Fenêtre utilisée

# Context: application-owned interface text; do not translate paths or product names.
native-preparing = Préparation…

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_selection = Réessayer la sélection de source

# Context: application-owned interface text; do not translate paths or product names.
native-clear_selected_source = Effacer la source sélectionnée

# Context: application-owned interface text; do not translate paths or product names.
native-retry_source_list = Recharger la liste des sources

# Context: application-owned interface text; do not translate paths or product names.
native-enable_plugin = Activer le plugin

# Context: application-owned interface text; do not translate paths or product names.
native-back_to_settings = Retour aux paramètres

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_preset = Son de fin prédéfini

# Context: application-owned interface text; do not translate paths or product names.
native-completion_sound_presets = Sons de fin prédéfinis

# Context: application-owned interface text; do not translate paths or product names.
native-return_to_controller = Revenir au contrôleur

# Context: application-owned interface text; do not translate paths or product names.
native-forget_paired_access = Oublier l’accès associé

# Context: application-owned interface text; do not translate paths or product names.
native-waiting = En attente…

# Context: application-owned interface text; do not translate paths or product names.
native-copy_url = Copier l’URL

# Context: application-owned interface text; do not translate paths or product names.
native-local_stdio = Local (stdio)

# Context: application-owned interface text; do not translate paths or product names.
native-dismiss_archive_error = Fermer l’erreur d’archivage

# Context: application-owned interface text; do not translate paths or product names.
native-reduce_motion = Réduire les animations

# Context: application-owned interface text; do not translate paths or product names.
native-motion = Animations

# Context: application-owned interface text; do not translate paths or product names.
native-pause_animations_in_background = Suspendre les animations en arrière-plan

# Context: application-owned interface text; do not translate paths or product names.
native-provider_usage = Utilisation des fournisseurs

# Context: application-owned interface text; do not translate paths or product names.
native-no_provider_accounts_yet = Aucun compte fournisseur pour le moment

# Context: application-owned interface text; do not translate paths or product names.
native-project_actions = Actions du projet

# Context: application-owned interface text; do not translate paths or product names.
native-icon = Icône

# Context: application-owned interface text; do not translate paths or product names.
native-run_on_worktree_creation = Exécuter à la création d’un worktree

# Context: application-owned interface text; do not translate paths or product names.
native-runs_on_new_worktrees = Exécuté sur les nouveaux worktrees

# Context: application-owned interface text; do not translate paths or product names.
native-available_in_project_files = Disponible dans les fichiers du projet

# Context: application-owned interface text; do not translate paths or product names.
native-review_and_import = Vérifier et importer

# Context: application-owned interface text; do not translate paths or product names.
native-loading_project_actions = Chargement des actions du projet…

# Context: application-owned interface text; do not translate paths or product names.
native-account_actions = Actions du compte

# Context: application-owned interface text; do not translate paths or product names.
native-restore_draft = Restaurer le brouillon

# Context: application-owned interface text; do not translate paths or product names.
native-provider_update_policy = Politique de mise à jour des fournisseurs

# Context: application-owned interface text; do not translate paths or product names.
native-open_on_github = Ouvrir sur GitHub

# Context: application-owned interface text; do not translate paths or product names.
native-no_checks_reported = Aucune vérification signalée.

# Context: application-owned interface text; do not translate paths or product names.
native-no_pull_requests_in_this_view = Aucune demande de fusion dans cette vue.

# Context: application-owned interface text; do not translate paths or product names.
native-check_host = Vérifier l’hôte

# Context: application-owned interface text; do not translate paths or product names.
native-checked = Vérifié

# Context: application-owned interface text; do not translate paths or product names.
native-install_agent = Installer l’agent

# Context: application-owned interface text; do not translate paths or product names.
native-local_synced = Local (synchronisé)

# Context: application-owned interface text; do not translate paths or product names.
native-title_model = Modèle de titre

# Context: application-owned interface text; do not translate paths or product names.
native-follow_thread_agent = Suivre l’agent du fil

# Context: application-owned interface text; do not translate paths or product names.
native-latest_turn = Dernier tour

# Context: application-owned interface text; do not translate paths or product names.
native-history = Historique

# Context: application-owned interface text; do not translate paths or product names.
native-checking_changes = Vérification des modifications…

# Context: application-owned interface text; do not translate paths or product names.
native-agent_provider_updates = Mises à jour des fournisseurs d’agents

# Context: application-owned interface text; do not translate paths or product names.
native-review = Revue

# Context: application-owned interface text; do not translate paths or product names.
native-new_messages_join_the_queue = Les nouveaux messages rejoignent la file

# Context: application-owned interface text; do not translate paths or product names.
native-attach_images_or_files = Joindre des images ou fichiers

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_connections = Plugins et connexions

# Context: application-owned interface text; do not translate paths or product names.
native-sessions = Sessions

# Context: application-owned interface text; do not translate paths or product names.
native-folder_on_connected_host = Dossier sur l’hôte connecté

# Context: application-owned interface text; do not translate paths or product names.
native-use_folder = Utiliser le dossier

# Context: application-owned interface text; do not translate paths or product names.
native-delete_image = Supprimer l’image

# Context: application-owned interface text; do not translate paths or product names.
native-view_boxd_build_logs = Voir les journaux de compilation boxd

# Context: application-owned interface text; do not translate paths or product names.
native-no_image_builds_yet = Aucune image compilée pour le moment.

# Context: application-owned interface text; do not translate paths or product names.
native-runtime = Environnement d’exécution

# Context: application-owned interface text; do not translate paths or product names.
native-your_account_plugins_are_available_when_you_sign_in_with_the_same_zuse_account = Les plugins de votre compte sont disponibles en vous connectant au même compte { -brand-name }.

# Context: application-owned interface text; do not translate paths or product names.
native-electron_only_preferences_were_preserved_with_the_backup_they_have_not_been_appl_1276c192 = Les préférences propres à Electron sont conservées dans la sauvegarde et ne sont pas appliquées aux paramètres GPUI.

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_are_backed_up_command_based_electron_plugins_are_not_ye_76dff728 = Les définitions de plugins locaux sont sauvegardées. GPUI ne prend pas encore en charge les plugins Electron basés sur des commandes.

# Context: application-owned interface text; do not translate paths or product names.
native-you_can_retry_an_interrupted_import_without_duplicating_chats = Vous pouvez reprendre une importation interrompue sans dupliquer les discussions.

# Context: application-owned interface text; do not translate paths or product names.
native-looking_for_electron_data = Recherche des données Electron…

# Context: application-owned interface text; do not translate paths or product names.
native-no_electron_profile_was_detected_on_this_computer = Aucun profil Electron détecté sur cet ordinateur.

# Context: application-owned interface text; do not translate paths or product names.
native-local_plugin_definitions_will_be_backed_up_command_based_electron_plugins_are_no_37441bc7 = Les définitions de plugins locaux seront sauvegardées. GPUI ne prend pas encore en charge les plugins Electron basés sur des commandes.

# Context: application-owned interface text; do not translate paths or product names.
native-imported_settings_replace_matching_gpui_preferences_other_gpui_preferences_stay_3e190ea2 = Les paramètres importés remplacent les préférences GPUI correspondantes. Les autres restent inchangées.

# Context: application-owned interface text; do not translate paths or product names.
native-no_matching_participants_you_can_type_any_username = Aucun participant correspondant. Vous pouvez saisir n’importe quel @username.

# Context: application-owned interface text; do not translate paths or product names.
native-inspect_the_tool_and_its_effects_before_authorizing_a_retry_saving_a_review_does_e9dcec1f = Vérifiez l’outil et ses effets avant d’autoriser un nouvel essai. Enregistrer une revue ne lance aucune exécution.

# Context: application-owned interface text; do not translate paths or product names.
native-no_uncertain_tool_outcomes_remain = Aucun résultat d’outil incertain ne subsiste.

# Context: application-owned interface text; do not translate paths or product names.
native-let_agents_inspect_and_interact_with_the_device_in_this_chat = Autoriser les agents à examiner et utiliser l’appareil dans cette discussion.

# Context: application-owned interface text; do not translate paths or product names.
native-checking_simulator_tools_on_the_chat_s_host = Vérification des outils de simulation sur l’hôte de la discussion…

# Context: application-owned interface text; do not translate paths or product names.
native-your_app_right_beside_your_chat = Votre application, juste à côté de votre discussion

# Context: application-owned interface text; do not translate paths or product names.
native-run_an_ios_simulator_or_android_emulator_on_this_chat_s_host = Exécutez un simulateur iOS ou un émulateur Android sur l’hôte de cette discussion.

# Context: application-owned interface text; do not translate paths or product names.
native-no_devices_found_create_a_simulator_in_xcode_or_an_avd_in_android_studio_then_refresh = Aucun appareil trouvé. Créez un simulateur dans Xcode ou un AVD dans Android Studio, puis actualisez.

# Context: application-owned interface text; do not translate paths or product names.
native-inline_review_threads_are_unavailable_refresh_or_open_this_pull_request_on_githu_857cf31e = Les fils de revue intégrés sont indisponibles. Actualisez ou ouvrez cette demande sur GitHub pour les lire.

# Context: application-owned interface text; do not translate paths or product names.
native-localhost_opens_on_this_device_open_a_detected_preview_from_a_new_tab_to_reach_y_6c40a9dc = Localhost s’ouvre sur cet appareil. Ouvrez un aperçu détecté dans un nouvel onglet pour accéder à l’autre appareil.

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_permissions_yet_choose_always_allow_on_an_approval_prompt_to_save_one = Aucune autorisation enregistrée. Choisissez Toujours autoriser dans une demande pour en enregistrer une.

# Context: application-owned interface text; do not translate paths or product names.
native-only_allow_once_is_available_for_this_request = Seule l’option Autoriser une fois est disponible pour cette demande.

# Context: application-owned interface text; do not translate paths or product names.
native-large_file_preview_is_truncated_and_read_only = L’aperçu du fichier volumineux est tronqué et en lecture seule.

# Context: application-owned interface text; do not translate paths or product names.
native-zuse_finds_light_and_dark_variants_automatically = { -brand-name } détecte automatiquement les variantes claires et sombres.

# Context: application-owned interface text; do not translate paths or product names.
native-themes_colors_fonts_and_motion_for_this_app = Thèmes, couleurs, polices et animations de cette application.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_your_system_or_pin_a_light_or_dark_scheme = Suivre le système ou fixer un thème clair ou sombre.

# Context: application-owned interface text; do not translate paths or product names.
native-capture_an_app_window_and_attach_it_to_a_chat = Capturer une fenêtre d’application et la joindre à une discussion.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_new_chats_start = Choisir comment démarrent les nouvelles discussions.

# Context: application-owned interface text; do not translate paths or product names.
native-use_this_computer_from_your_phone_a_browser_or_another_computer = Utiliser cet ordinateur depuis votre téléphone, un navigateur ou un autre ordinateur.

# Context: application-owned interface text; do not translate paths or product names.
native-how_the_file_editor_saves_wraps_and_lists_files = Enregistrement, retour à la ligne et liste des fichiers dans l’éditeur.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_when_zuse_alerts_you_about_agent_activity = Choisir quand { -brand-name } vous avertit de l’activité des agents.

# Context: application-owned interface text; do not translate paths or product names.
native-start_relay_once_to_save_its_configuration = Démarrer le relais une fois pour enregistrer sa configuration.

# Context: application-owned interface text; do not translate paths or product names.
native-leave_both_fields_blank_to_resume_the_saved_relay = Laisser les deux champs vides pour reprendre le relais enregistré.

# Context: application-owned interface text; do not translate paths or product names.
native-private_token_file_on_this_computer = Fichier de jeton privé sur cet ordinateur.

# Context: application-owned interface text; do not translate paths or product names.
native-name_threads_with_the_session_agent = Nommer les fils avec l’agent de session

# Context: application-owned interface text; do not translate paths or product names.
native-retry_thread_naming_settings = Recharger les paramètres de nommage

# Context: application-owned interface text; do not translate paths or product names.
native-workspace_defaults_and_your_personal_app_preferences = Valeurs par défaut de l’espace de travail et préférences personnelles.

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_a_newer_version_of_zuse = Rechercher une nouvelle version de { -brand-name }.

# Context: application-owned interface text; do not translate paths or product names.
native-updates_itself_from_package_manager = Installé avec { $manager }. { -brand-name } se met à jour tout seul, et brew upgrade fonctionne aussi.

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager = Installé avec { $manager }. Pour mettre à jour, exécutez : { $command }

# Context: application-owned interface text; do not translate paths or product names.
native-update_with_package_manager_steps = Vous avez installé { -brand-name } avec { $manager }. Exécutez { $command } dans un terminal pour mettre à jour. Une nouvelle version peut mettre quelques jours à y arriver.

# Context: application-owned interface text; do not translate paths or product names.
native-copy_update_command = Copier la commande

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on = Vérifier les installations, connexions et abonnements utilisés par chaque fournisseur.

# Context: application-owned interface text; do not translate paths or product names.
native-only_workspace_administrators_can_manage_these_connections = Seuls les administrateurs de l’espace de travail peuvent gérer ces connexions.

# Context: application-owned interface text; do not translate paths or product names.
native-connect_tools_from_the_catalog_so_agents_can_use_them_in_any_chat = Connecter des outils du catalogue pour que les agents les utilisent dans toutes les discussions.

# Context: application-owned interface text; do not translate paths or product names.
native-applies_when_a_chat_first_uses_plugins_existing_plugin_sessions_keep_their_workspace = S’applique à la première utilisation de plugins dans une discussion. Les sessions existantes conservent leur espace de travail.

# Context: application-owned interface text; do not translate paths or product names.
native-plugins_give_agents_access_to_the_tools_you_already_use_in_any_chat = Les plugins donnent aux agents accès à vos outils habituels dans toutes les discussions.

# Context: application-owned interface text; do not translate paths or product names.
native-this_workspace_is_on_another_computer = Cet espace de travail se trouve sur un autre ordinateur

# Context: application-owned interface text; do not translate paths or product names.
native-group_sessions_however_you_like = Regroupez les sessions comme vous le souhaitez

# Context: application-owned interface text; do not translate paths or product names.
native-choose_a_known_repository_or_enter_a_path_on_the_engine_host = Choisir un dépôt connu ou saisir un chemin sur l’hôte du moteur.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_file_preview_editing_is_disabled = Aperçu partiel du fichier · Modification désactivée

# Context: application-owned interface text; do not translate paths or product names.
native-choose_where_new_worktrees_are_created_on_this_computer_existing_threads_keep_th_3906f74d = Choisir l’emplacement des nouveaux worktrees sur cet ordinateur. Les fils existants conservent leurs dossiers.

# Context: application-owned interface text; do not translate paths or product names.
native-local_storage_for_new_agent_worktrees = Stockage local des nouveaux worktrees d’agents.

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_read_or_change_this_computer_s_worktree_location = Reconnectez-vous pour lire ou modifier l’emplacement des worktrees de cet ordinateur.

# Context: application-owned interface text; do not translate paths or product names.
native-this_folder_has_more_entries_enter_a_specific_path_to_open_it = Ce dossier contient d’autres éléments. Saisissez un chemin précis pour l’ouvrir.

# Context: application-owned interface text; do not translate paths or product names.
native-remove_this_thread_from_the_workspace_this_cannot_be_undone_here_project_files_are_kept = Retirer ce fil de l’espace de travail ? Cette action ne peut pas être annulée ici. Les fichiers du projet sont conservés.

# Context: application-owned interface text; do not translate paths or product names.
native-reconnect_to_manage_this_thread = Reconnectez-vous pour gérer ce fil.

# Context: application-owned interface text; do not translate paths or product names.
native-this_thread_is_no_longer_in_the_workspace = Ce fil ne se trouve plus dans l’espace de travail.

# Context: application-owned interface text; do not translate paths or product names.
native-saved_variables_will_be_cleared = Les variables enregistrées seront effacées.

# Context: application-owned interface text; do not translate paths or product names.
native-detailed_output_is_unavailable_for_this_result = La sortie détaillée est indisponible pour ce résultat.

# Context: application-owned interface text; do not translate paths or product names.
native-embedded_pages_are_unavailable_in_this_browser_open_the_url_in_a_new_tab = Les pages intégrées sont indisponibles dans ce navigateur. Ouvrez l’URL dans un nouvel onglet.

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_running_project_preview_above_or_enter_a_website_address = Ouvrir l’aperçu d’un projet en cours ci-dessus, ou saisir une adresse de site.

# Context: application-owned interface text; do not translate paths or product names.
native-project_proxy_urls_are_local_to_the_execution_computer_use_a_published_url_from_f4d971d6 = Les URL proxy du projet sont locales à l’ordinateur d’exécution. Utilisez une URL publiée dans ce navigateur.

# Context: application-owned interface text; do not translate paths or product names.
native-this_permanently_removes_all_conversations_cloud_files_and_recovery_backups_for_cb2de551 = Cela supprime définitivement toutes les conversations, les fichiers cloud et les sauvegardes de récupération de cette discussion. Cette action est irréversible.

# Context: application-owned interface text; do not translate paths or product names.
native-push_this_branch_first_blank_base_and_repository_use_hosted_defaults = Poussez d’abord cette branche. Une base et un dépôt vides utilisent les valeurs hébergées par défaut.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_status_actions_are_unavailable = État partiel. Actions indisponibles.

# Context: application-owned interface text; do not translate paths or product names.
native-save_local_edits_before_returning_to_your_controller = Enregistrez les modifications locales avant de revenir au contrôleur.

# Context: application-owned interface text; do not translate paths or product names.
native-this_reloads_the_tab_save_local_drafts_first = Cela recharge l’onglet. Enregistrez d’abord les brouillons locaux.

# Context: application-owned interface text; do not translate paths or product names.
native-choose_how_the_app_animates = Choisir les animations de l’application.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_system_motion_preferences_keep_animations_still_or_allow_motion = Suivre les préférences d’animation du système, désactiver les animations ou les autoriser.

# Context: application-owned interface text; do not translate paths or product names.
native-keep_animations_still_while_the_app_is_out_of_focus = Suspendre les animations lorsque l’application n’est pas au premier plan.

# Context: application-owned interface text; do not translate paths or product names.
native-usage_and_plan_information_reported_by_your_signed_in_agents = Utilisation et forfaits signalés par vos agents connectés.

# Context: application-owned interface text; do not translate paths or product names.
native-sign_in_to_an_agent_to_see_its_plan_and_usage_here = Connectez-vous à un agent pour voir son forfait et son utilisation ici.

# Context: application-owned interface text; do not translate paths or product names.
native-save_commands_for_this_project_and_run_them_in_the_selected_thread_s_checkout = Enregistrer des commandes pour ce projet et les exécuter dans la copie de travail du fil sélectionné.

# Context: application-owned interface text; do not translate paths or product names.
native-open_a_thread_in_a_project_to_manage_its_actions = Ouvrir un fil dans un projet pour gérer ses actions.

# Context: application-owned interface text; do not translate paths or product names.
native-commands_run_only_when_you_choose_run_or_when_enabled_for_new_worktrees = Les commandes ne s’exécutent que si vous choisissez Exécuter ou si elles sont activées pour les nouveaux worktrees.

# Context: application-owned interface text; do not translate paths or product names.
native-run_this_setup_command_when_a_new_worktree_is_created = Exécuter cette commande de configuration à la création d’un worktree.

# Context: application-owned interface text; do not translate paths or product names.
native-no_saved_actions_yet_add_a_command_or_import_one_below = Aucune action enregistrée. Ajoutez une commande ou importez-en une ci-dessous.

# Context: application-owned interface text; do not translate paths or product names.
native-read_only_preview_restore_this_chat_to_continue_working = Aperçu en lecture seule. Restaurez cette discussion pour continuer.

# Context: application-owned interface text; do not translate paths or product names.
native-usage_not_reported_for_this_account = Utilisation non signalée pour ce compte.

# Context: application-owned interface text; do not translate paths or product names.
native-recovered_drafts_review_chat_and_queue_before_restoring = Brouillons récupérés · Vérifier la discussion et la file avant de restaurer

# Context: application-owned interface text; do not translate paths or product names.
native-choose_which_agent_and_model_automatically_name_new_threads_on_this_computer = Choisir l’agent et le modèle qui nomment automatiquement les nouveaux fils sur cet ordinateur.

# Context: application-owned interface text; do not translate paths or product names.
native-follow_the_thread_s_agent_or_choose_a_specific_model_this_does_not_change_your_chat_model = Suivre l’agent du fil ou choisir un modèle précis. Cela ne change pas le modèle de discussion.

# Context: application-owned interface text; do not translate paths or product names.
native-partial_snapshot_refresh_to_check_for_more_changes = Instantané partiel — actualisez pour rechercher d’autres modifications.

# Context: application-owned interface text; do not translate paths or product names.
native-this_removes_the_saved_cloud_image_and_stops_its_storage_charges_existing_worksp_8658360a = Cela supprime l’image cloud enregistrée et arrête ses frais de stockage. Les espaces de travail, conversations et fichiers existants sont conservés. Compilez une autre image avant de démarrer de nouveaux espaces.

# Context: application-owned interface text; do not translate paths or product names.
native-undo = Annuler

# Context: application-owned interface text; do not translate paths or product names.
native-redo = Rétablir

# Context: application-owned interface text; do not translate paths or product names.
native-cut = Couper

# Context: application-owned interface text; do not translate paths or product names.
native-paste = Coller

# Context: application-owned interface text; do not translate paths or product names.
native-select_all = Tout sélectionner

# Context: application-owned interface text; do not translate paths or product names.
native-hide_zuse = Masquer { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-hide_others = Masquer les autres

# Context: application-owned interface text; do not translate paths or product names.
native-show_all = Tout afficher

# Context: application-owned interface text; do not translate paths or product names.
native-quit_zuse = Quitter { -brand-name }

# Context: application-owned interface text; do not translate paths or product names.
native-minimize = Réduire

# Context: application-owned interface text; do not translate paths or product names.
native-zoom = Zoom

# Context: application-owned interface text; do not translate paths or product names.
native-close_window = Fermer la fenêtre

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_system = Apparence : système

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_light = Apparence : claire

# Context: application-owned interface text; do not translate paths or product names.
native-appearance_dark = Apparence : sombre

# Context: application-owned interface text; do not translate paths or product names.
native-services = Services

# Context: application-owned interface text; do not translate paths or product names.
native-loading_diff = Chargement des différences

# Context: application-owned interface text; do not translate paths or product names.
native-merging = Fusion en cours

# Context: application-owned interface text; do not translate paths or product names.
native-requirements = PRÉREQUIS

# Context: application-owned interface text; do not translate paths or product names.
native-load_more = Charger plus…

# Context: application-owned interface text; do not translate paths or product names.
native-discard_changes = Abandonner les modifications

# Context: application-owned interface text; do not translate paths or product names.
native-check_for_updates = Rechercher des mises à jour

# Context: application-owned interface text; do not translate paths or product names.
native-usage_appears_after_the_first_response = L’utilisation apparaît après la première réponse.

# Context: application-owned interface text; do not translate paths or product names.
native-agent_access = ACCÈS DES AGENTS

# Context: application-owned interface text; do not translate paths or product names.
native-delete_saved_image = Supprimer l’image enregistrée ?

# Context: application-owned interface text; do not translate paths or product names.
native-previous_builds = Compilations précédentes

# Context: application-owned interface text; do not translate paths or product names.
native-light = Clair

# Context: application-owned interface text; do not translate paths or product names.
native-dark = Sombre

# Context: application-owned interface text; do not translate paths or product names.
native-keyboard_shortcuts_for_the_browser_workspace = Raccourcis clavier de l’espace de travail web.

# Context: application-owned interface text; do not translate paths or product names.
native-verify_what_s_installed_signed_in_and_which_subscription_each_provider_runs_on_bc027e5e = Vérifier les installations, connexions et abonnements utilisés par chaque fournisseur.

# Context: application-owned interface text; do not translate paths or product names.
native-your_zuse_account_and_the_tools_shared_across_your_agents = Votre compte { -brand-name } et les outils partagés entre vos agents.

# Context: application-owned interface text; do not translate paths or product names.
native-provider_accounts_plans_and_current_usage = Comptes fournisseurs, forfaits et utilisation actuelle.

# Context: application-owned interface text; do not translate paths or product names.
native-read_saved_conversations_or_restore_them_to_your_workspace = Lire les conversations enregistrées ou les restaurer dans votre espace de travail.

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces_beta = Espaces de travail cloud (bêta)

# Context: application-owned interface text; do not translate paths or product names.
native-no_other_computers_yet = Aucun autre ordinateur pour le moment

# Context: application-owned interface text; do not translate paths or product names.
native-cloud_workspaces = Espaces de travail cloud

# Context: application-owned interface text; do not translate paths or product names.
native-accounts_usage = Comptes et utilisation

# Context: application-owned interface text; do not translate paths or product names.
native-connect_github_and_your_coding_agents_then_keep_work_running_when_this_app_is_closed = Connectez GitHub et vos agents de programmation pour poursuivre le travail lorsque cette application est fermée.

# Product name remains unchanged in every language.
-brand-name = Zuse

# Label, accessibility name and preview notice belong to the language control.
native-language_settings = { common-language }
    .aria-label = { common-language }
    .description = { common-draftNotice }

# Context: application-owned interface text.
native-partial_changes = Instantané partiel — certaines modifications n’ont pas pu être chargées.

# Context: application-owned interface text.
native-copy_checkout = Copier la commande de checkout

# Context: application-owned interface text.
native-base_conflicts = GitHub signale des conflits avec la branche de base.

# Context: application-owned interface text.
native-forked_from = Créé à partir de

# Context: application-owned interface text.
native-up = Dossier parent

# Context: application-owned interface text.
native-drop_to_mention = Déposer pour mentionner

# Context: application-owned interface text.
native-in_home = Dans le dossier personnel

# Context: application-owned interface text.
native-current = ACTUEL

# Context: application-owned interface text.
native-agent_options = Options des agents

# Context: new-chat landing screen and local account status.
native-what_build_today = Que voulez-vous créer aujourd’hui ?

# Context: new-chat landing screen and local account status.
native-what_build_in = Que voulez-vous créer dans { $name } ?

# Context: new-chat landing screen and local account status.
native-start_conversation_shortcut = Démarrez une conversation avec Cmd/Ctrl N

# Context: new-chat landing screen and local account status.
native-archived_threads = Fils archivés

# Context: new-chat landing screen and local account status.
native-no_matching_threads = Aucun fil correspondant

# Context: new-chat landing screen and local account status.
native-try_title_project_branch = Essayez un titre, un projet ou une branche

# Context: new-chat landing screen and local account status.
native-composer_placeholder = Demandez n'importe quoi…

# Context: new-chat landing screen and local account status.
native-agent_default = Valeur par défaut de l’agent

# Context: new-chat landing screen and local account status.
native-reconnecting = Reconnexion à votre moteur…

# Context: new-chat landing screen and local account status.
native-loading_account = Chargement du compte…

# Context: new-chat landing screen and local account status.
native-account_unavailable = Compte indisponible

# Context: new-chat landing screen and local account status.
native-reconnect_account = Reconnectez cet ordinateur pour charger la session de compte enregistrée.

# Context: new-chat landing screen and local account status.
native-local_workspace = Espace de travail local

# Context: new-chat landing screen and local account status.
native-no_messages_archived = Aucun message dans cette discussion archivée.

# Labels for conversation and composer keyboard commands.
native-shortcut_previous_message = Message envoyé précédent
native-shortcut_next_message = Message envoyé suivant
native-shortcut_queue_message = Mettre le message en attente
native-shortcut_delete_line_start = Supprimer jusqu’au début de la ligne
native-shortcut_delete_line_end = Supprimer jusqu’à la fin de la ligne
native-shortcut_delete_word = Supprimer le mot précédent
native-shortcut_stop_agent = Arrêter l’agent (appuyer deux fois)
native-shortcut_show_shortcuts = Raccourcis clavier
native-shortcut_sensitive_text = Afficher ou masquer le texte sensible
native-shortcut_find_in_chat = Rechercher dans le chat
native-shortcut_model_picker = Ouvrir le sélecteur de modèle
native-shortcut_reasoning = Changer le niveau de raisonnement
native-shortcut_fast_mode = Activer ou désactiver le mode rapide
native-shortcut_tool_details = Développer ou réduire les détails des outils
native-shortcut_task_list = Afficher ou masquer la liste des tâches
native-shortcut_stop_background = Arrêter les tâches en arrière-plan
native-shortcut_yank = Coller le texte supprimé
native-shortcut_yank_pop = Parcourir les textes supprimés
native-shortcut_stash = Mettre le brouillon de côté
native-shortcut_history = Rechercher dans les messages envoyés

# Context: composer add menu and plan mode toggle.
native-composer_add_to_message = Ajouter au message

# Context: composer add menu and plan mode toggle.
native-composer_attach_images = Joindre des images

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_description = Examine et propose sans modifier les fichiers.

# Context: composer add menu and plan mode toggle.
native-composer_plan_mode_unavailable = Non disponible pour cet agent

# Context: composer add menu and plan mode toggle.
native-composer_plan_chip = Plan

# Context: composer add menu and plan mode toggle.
native-composer_cloud_plan_unavailable = Le mode plan n’est pas disponible pour les lancements cloud. Désactivez-le avant de commencer.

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
native-whats_new_summary = { $added } nouveautés · { $changed } améliorations · { $fixed } corrections

# Context: "What's new" dialog primary button; closes it and hides the sidebar card for this version.
native-whats_new_got_it = Compris

# Context: "What's new" dialog footer link to the website changelog with every release.
native-whats_new_all_releases = Toutes les versions

# Context: "What's new" dialog footer button; opens this release's full notes on the website changelog.
native-whats_new_full_release = Notes de version complètes

# Context: "What's new" dialog footer, shows the next newer release.
native-whats_new_next = Suivant

# Context: "What's new" dialog footer, accessible label for the button showing the previous (older) release.
native-whats_new_previous = Précédent

# Context: "What's new" dialog, link to the rest of a release's notes. $count (number): changes not listed.
native-whats_new_more_plural =
    { $count ->
        [one] 1 autre changement
       *[other] { $count } autres changements
    }

# Context: tooltip on the close button of the sidebar "What's new" card.
native-whats_new_dismiss = Masquer

# Context: accessible label of the sidebar "What's new" card. $version (string): release version.
native-whats_new_open = Ouvrir les nouveautés de Zuse { $version }

# Context: app menu item under "Check for Updates", opens the release notes dialog for this version.
native-whats_new_menu = Nouveautés





# Context: composer tray, Background work row: running subagents. $count (number).
native-background_work_agents_plural =
    { $count ->
        [one] 1 agent
       *[other] { $count } agents
    }

# Context: composer tray, Background work row: running background processes. $count (number).
native-background_work_tasks_plural =
    { $count ->
        [one] 1 tâche
       *[other] { $count } tâches
    }

# Context: composer tray, accessible label of the Background work row while collapsed.
native-background_work_expand = Afficher le travail en arrière-plan

# Context: composer tray, accessible label of the Background work row while expanded.
native-background_work_collapse = Masquer le travail en arrière-plan

# Context: composer tray, accessible label of a running subagent row; opens its transcript.
native-background_work_open_agent = Ouvrir l’agent

# Context: composer, caption under an attached context card's title (for example a pull request under review).
native-context_for_message = Contexte pour ce message

# Context: Settings, Storage: line under the page title.
native-storage_description = Voyez ce que Zuse conserve sur cet ordinateur et supprimez ce qui est inutile.

# Context: Settings, Storage: heading over what Zuse keeps on disk. $size (string): total, e.g. 9.2 GB.
native-storage_used = Zuse utilise { $size }

# Context: Settings, Storage: under the heading. $size (string): free space on the disk.
native-storage_free = { $size } libres sur ce disque

# Context: Settings, Storage: under the Worktrees row.
native-storage_worktrees_detail = Dossiers des chats non archivés

# Context: Settings, Storage: row for files saved from archived chats.
native-storage_archives = Fichiers archivés

# Context: Settings, Storage: under that row.
native-storage_archives_detail = Fichiers hors de Git, conservés depuis les chats archivés

# Context: Settings, Storage: row for the saved starting point of each chat's latest turn.
native-storage_turns = Dernières modifications

# Context: Settings, Storage: under that row.
native-storage_turns_detail = État avant le dernier tour de chaque chat, pour la vue des modifications

# Context: Settings, Storage: row for the conversations themselves.
native-storage_chats = Chats

# Context: Settings, Storage: under that row.
native-storage_chats_detail = Messages et historique

# Context: Settings, Storage: heading of the automatic cleanup card.
native-storage_cleanup = Nettoyage automatique

# Context: Settings, Storage: label of the age menu.
native-storage_limit = Supprimer les gros fichiers des chats archivés

# Context: Settings, Storage: under the age menu's label.
native-storage_limit_detail = Le chat, son code et les petits fichiers restent. Vous seul supprimez les copies de dépôts et les bases de données.

# Context: Settings, Storage: age menu, off.
native-storage_never = Jamais

# Context: Settings, Storage: age menu. $count (number): days after the chat was archived.
native-storage_days_plural =
    { $count ->
        [one] Après 1 jour
       *[other] Après { $count } jours
    }

# Context: Settings, Storage: heading over the list of archives with large files.
native-storage_large = Gros fichiers des chats archivés

# Context: Settings, Storage: under that heading.
native-storage_large_detail = Ils reviennent quand vous restaurez le chat, sauf si vous les supprimez.

# Context: Settings, Storage: shown instead of the list.
native-storage_empty = Aucun gros fichier dans les chats archivés.

# Context: Settings, Storage: title of an archive whose chat is not known.
native-storage_unknown = Chat inconnu

# Context: Settings, Storage: button removing every listed large file.
native-storage_remove_all = Tout supprimer

# Context: Settings, Storage: button removing one file, or an archive's files.
native-storage_remove = Supprimer

# Context: Settings, Storage: button showing more archives.
native-storage_show_more = Afficher plus

# Context: Settings, Storage: dialog title. $size (string): what will be freed.
native-storage_confirm = Supprimer { $size } de fichiers ?

# Context: Settings, Storage: dialog text.
native-storage_confirm_body = Ils ne pourront pas être récupérés. Le chat, son code et les petits fichiers restent.

# Context: Settings, Storage: dialog warning for repository copies and databases.
native-storage_confirm_work = Il peut s'y trouver du travail qui n'est enregistré nulle part ailleurs.

# Context: Settings, Storage: dialog title when choosing an age limit.
native-storage_confirm_limit = Supprimer automatiquement les gros fichiers ?

# Context: Settings, Storage: dialog text. $size (string): what is removed right away.
native-storage_confirm_limit_now = { $size } seront supprimés maintenant, puis d'autres quand les archives atteindront cet âge. Les fichiers supprimés ne pourront pas être récupérés. Le chat, son code et les petits fichiers restent.

# Context: menu of Zuse's icon in the macOS menu bar or the Windows or Linux tray.
# Heading over the chats and Interns waiting for the user's answer or approval.
native-tray_needs_you = En attente de votre réponse

# Context: tray menu, heading over the chats whose agent is running.
native-tray_working = En cours

# Context: tray menu, heading over the chats used last.
native-tray_recent = Récentes

# Context: tray menu, last row under a heading, opens Zuse. $count (number): chats left out.
native-tray_more_plural =
    { $count ->
        [one] 1 autre…
       *[other] { $count } autres…
    }

# Context: tray menu, a chat that has no title yet.
native-tray_untitled_chat = Discussion sans titre

# Context: tray menu, captures the window in front and adds it to a chat.
native-tray_capture_appshot = Capturer une application…

# Context: tray menu while Appshots are turned off, opens their settings.
native-tray_set_up_appshots = Configurer les captures d’applications…

# Context: tray menu, shows Zuse's window.
native-tray_open_zuse = Ouvrir { -brand-name }

# Context: notification shown once, when the last window closes and Zuse stays in the tray.
native-tray_still_running = { -brand-name } est toujours en cours d’exécution

# Context: text of the same notification.
native-tray_still_running_body = Vos agents continuent de travailler. Ouvrez ou quittez { -brand-name } depuis son icône dans la zone de notification.

# Context: Settings, Storage: kind of file, an application.
native-storage_app = Application

# Context: Settings, Storage: kind of file.
native-storage_installer = Programme d'installation

# Context: Settings, Storage: kind of file.
native-storage_test_results = Résultats de tests

# Context: Settings, Storage: kind of file, a code library bundle.
native-storage_framework = Framework

# Context: Settings, Storage: kind of file, such as a zip.
native-storage_compressed = Fichier compressé

# Context: Settings, Storage: kind of folder, a Git repository.
native-storage_repository = Copie de dépôt

# Context: Settings, Storage: kind of file.
native-storage_database = Base de données

# Context: Settings, Storage: kind of file, anything else.
native-storage_file = Fichier

# Context: Settings, Storage: while sizes are read.
native-storage_measuring = Mesure en cours…

# Context: Settings, Storage: the selected computer runs an older version.
native-storage_outdated = Mettez à jour Zuse sur cet ordinateur pour voir son stockage.

# Context: Settings, General: switch that covers sensitive text on screen.
native-hide_sensitive_text = Masquer le texte sensible

# Context: Settings, General: under that switch.
native-hide_sensitive_text_detail = Masque les clés, les mots de passe, les adresses e-mail et IP ainsi que les montants pendant que vous partagez ou enregistrez votre écran. La copie et l’envoi utilisent toujours le vrai texte.

# Context: tooltip of the button in the window's corner while that switch is on. It turns the switch off.
native-show_sensitive_text = Afficher le texte sensible

# Context: in the middle of a window that is covered as a whole while that switch is on, above the button that turns the switch off.
native-window_covered = Cette fenêtre est recouverte tant que le texte sensible est masqué.

native-compact_idle_group = Longues discussions

native-compact_idle = Compacter les longues discussions Claude

native-compact_idle_detail = Après une pause, Claude doit relire une longue discussion, ce qui est lent et consomme davantage de votre forfait. La compacter la remplace par un résumé, ce qui consomme aussi une partie de votre forfait.

native-compact_idle_on_return = À mon retour

native-compact_idle_before_expiry = Avant l'expiration du cache

native-compact_idle_never = Jamais

native-compact_idle_on_return_detail = Un bouton Compacter apparaît dans la zone de message dès que Claude n'a plus la discussion en cache.

native-compact_idle_before_expiry_detail = Zuse compacte une discussion inactive peu avant l'expiration du cache. C'est environ une heure après son dernier tour avec un abonnement, et cinq minutes avec une clé API.

native-compact_offer = Compacter

native-compact_confirm = Compacter cette discussion ?

native-compact_confirm_detail = Claude ne l'a plus en cache et devrait la relire entièrement à votre prochain message. La compacter n'en garde qu'un résumé et consomme un peu de votre forfait. Vos messages restent ici.

native-keep_awake_group = Veille

native-keep_awake = Garder cet ordinateur éveillé

native-keep_awake_detail = Empêche la mise en veille pendant qu'une discussion travaille. L'écran peut quand même s'éteindre. Fermer le capot ou choisir la mise en veille endort toujours l'ordinateur.

native-keep_awake_plugged_in = Sur secteur

native-keep_awake_always = Toujours

native-keep_awake_never = Jamais

native-keep_awake_for_chat = Gardé éveillé pour « { $chat } »

native-keep_awake_for_chats_plural =
    { $count ->
        [one] Gardé éveillé pour 1 discussion
       *[other] Gardé éveillé pour { $count } discussions
    }

native-keep_awake_elsewhere = Gardé éveillé pour une discussion d'un autre espace de travail

native-keep_awake_on_battery = Une discussion travaille, mais cet ordinateur est sur batterie et peut se mettre en veille.

native-keep_awake_no_login_session = Non disponible ici. Linux ne le permet que dans une session ouverte, et Zuse fonctionne sans session.

native-keep_awake_unsupported = Non disponible ici. Le système de cet ordinateur ne le propose pas.

native-keep_awake_this_computer = Cet ordinateur est gardé éveillé

native-keep_awake_computer = { $computer } est gardé éveillé

native-keep_awake_computers_plural =
    { $count ->
        [one] 1 ordinateur gardé éveillé
       *[other] { $count } ordinateurs gardés éveillés
    }

native-keep_awake_when = Garder éveillé

native-keep_awake_when_detail = Pas de mise en veille pendant qu'une discussion travaille. Fermer le capot l'endort quand même.

native-keep_awake_also_on_battery = Aussi sur batterie

native-keep_awake_also_on_battery_detail = Reste éveillé même débranché. Use plus de batterie.

native-keep_awake_can_sleep = Cet ordinateur peut se mettre en veille

native-keep_awake_computer_can_sleep = { $computer } peut se mettre en veille

# Context: Approval card, a short button next to "Allow once": allow it for the whole chat.
native-permission_this_chat = Cette discussion

# Context: Approval card, a short button next to "Allow once": allow it in the whole project from now on.
native-permission_always = Toujours

# Context: Approval card, tooltip of the picker; quotes the two buttons.
native-permission_scope_tip = Ce que « Cette discussion » et « Toujours » autorisent

# Context: Chat, an MCP server's view: button that agrees to what an MCP server's view asks.
native-mcp_app_allow = Autoriser

# Context: Chat, an MCP server's view: button that agrees, and to the same tool again while this view is open.
native-mcp_app_always = Toujours autoriser ici

# Context: Chat, an MCP server's view: button that refuses what an MCP server's view asks.
native-mcp_app_deny = Ne pas autoriser

# Context: Chat, an MCP server's view: question above the tool's arguments. $tool is the tool's name, $server the MCP server's.
native-mcp_app_run_tool = Autoriser cette vue à exécuter « { $tool } » sur { $server } ?

# Context: Chat, an MCP server's view: question above a web address.
native-mcp_app_open_link = Ouvrir ce lien ?

# Context: Chat, an MCP server's view: question above the message. $server is the MCP server's name.
native-mcp_app_send_message = Envoyer ce message de { $server } dans la discussion ?

# Context: Chat, an MCP server's view: question above a file name.
native-mcp_app_save_file = Enregistrer ce fichier ?

# Context: Chat, an MCP server's view: button.
native-mcp_app_full_screen = Plein écran

# Context: Chat, an MCP server's view: button.
native-mcp_app_exit_full_screen = Quitter le plein écran

# Context: Chat, an MCP server's view: chip: the view can no longer reach its server.
native-mcp_app_ended = Hors ligne

# Context: Chat, an MCP server's view: tooltip of the chip.
native-mcp_app_ended_detail = La session de l’agent est terminée. Voici le dernier résultat.

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_loading = Chargement de la vue…

# Context: Chat, an MCP server's view: in place of the view.
native-mcp_app_waiting = En attente de la connexion…

# Context: Chat, an MCP server's view: in place of the view, when the tool had no plain result.
native-mcp_app_failed = Impossible d’afficher cette vue.

# Context: Chat, an MCP server's view: above the tool's plain result.
native-mcp_app_failed_result = Impossible d’afficher cette vue. Voici le résultat de l’outil.

# Context: Chat, an MCP server's view: button that loads the view again.
native-mcp_app_retry = Réessayer
# Context: Shown on an agent's question when its answer could not leave: the chat's computer is not connected. The answer is kept.
native-question_not_connected = Pas de connexion, votre réponse n’a pas été envoyée.

# Context: Prompt links. Notice: an opened prompt link carries no text.
native-prompt_link_no_prompt = Ce lien ne contient pas de prompt.

# Context: Prompt links. Notice: an opened prompt link's text is over the limit.
native-prompt_link_too_long = Le prompt du lien dépasse 8 000 caractères.

# Context: Prompt links. Notice: every character of an opened prompt link was invisible.
native-prompt_link_only_hidden = Le prompt du lien n’a aucun texte visible.

# Context: Prompt links. Notice: an opened prompt link's repository isn't an address.
native-prompt_link_bad_repository = Le dépôt indiqué dans ce lien est illisible.

# Context: Prompt links. Notice: the new chat for a prompt link couldn't open.
native-prompt_link_no_chat = Impossible d’ouvrir un chat pour ce lien.

# Context: Prompt links. Button on a message you sent: copies a link that opens Zuse with this message written.
native-prompt_link_copy = Copier le lien du prompt

# Context: Prompt links. Notice after copying a prompt link.
native-prompt_link_copied = Lien du prompt copié

# Context: Prompt links. Notice after copying a prompt link of a message that also has attachments.
native-prompt_link_copied_text = Lien copié sans les fichiers ni les notes

# Context: Prompt links. Notice: the text can't be a prompt link.
native-prompt_link_copy_too_long = Plus de 8 000 caractères : trop long.

# Context: Prompt links. Notice: nothing visible to put in a prompt link.
native-prompt_link_copy_empty = Il n’y a pas de texte à mettre dans un lien.

# Context: Prompt links. Dialog title: a prompt from a link, shown before it becomes a draft.
native-prompt_link_review_title = Vérifiez d’abord ce prompt

# Context: Prompt links. Dialog text under "Check this prompt first".
native-prompt_link_review_body = Il vient d’un lien. Rien n’est envoyé tant que vous ne l’envoyez pas.

# Context: Prompt links. Dialog title: a prompt link opened while the new chat already has a draft.
native-prompt_link_draft_title = Vous avez un brouillon non envoyé

# Context: Prompt links. Dialog text under "You have an unsent draft".
native-prompt_link_draft_body = Ajoutez le prompt de ce lien en dessous, ou remplacez son texte.

# Context: Prompt links. Dialog warning. $count (number): characters removed from the prompt.
native-prompt_link_hidden_plural =
    { $count ->
        [one] 1 caractère invisible a été retiré.
       *[other] { $count } caractères invisibles ont été retirés.
    }

# Context: Prompt links. Dialog warning: the prompt has long web addresses.
native-prompt_link_addresses = Le champ de message raccourcit les adresses web. Ici, elles sont complètes.

# Context: Prompt links. Dialog button: put the prompt below the draft.
native-prompt_link_add = Ajouter au brouillon

# Context: Prompt links. Dialog button: put the prompt in place of the draft's text.
native-prompt_link_replace = Remplacer le texte

# Context: Prompt links. Dialog button: write the prompt into a new chat.
native-prompt_link_use = Utiliser le prompt

# Context: Prompt links. Notice. $name (text): the agent or model a prompt link asked for.
native-prompt_link_unavailable = { $name } indisponible, choix par défaut

# Context: Settings, Voice: page subtitle.
native-dictation_about = Parlez au lieu de taper.

# Context: Settings, Voice: label of the choice of who turns speech into text.
native-dictation_listener = Transcrire avec

# Context: A choice under "Transcribe with": the speech recognition built into macOS.
native-dictation_system = Reconnaissance vocale d’Apple

# Context: Under "Apple speech recognition".
native-dictation_system_note = L’audio reste sur ce Mac.

# Context: A choice under "Transcribe with": Zuse’s own speech model.
native-dictation_local = Cet ordinateur

# Context: Under "This computer".
native-dictation_local_note = Rapide, 14 langues. L’audio reste sur cet ordinateur.

# Context: A choice under "Transcribe with": a slower speech model that knows about 100 languages.
native-dictation_multilingual = Cet ordinateur, plus de langues

# Context: Under "This computer, more languages".
native-dictation_multilingual_note = Plus lent, environ 100 langues. L’audio reste sur cet ordinateur.

# Context: Under the choice "Codex".
native-dictation_codex_note = Envoie l’audio à OpenAI avec votre connexion Codex.

# Context: Settings, Voice: Codex was chosen but nobody is signed in to it on this computer.
native-dictation_codex_missing = Connectez-vous à Codex dans Agents pour l’utiliser.

# Context: Settings, Voice: row about the downloaded speech model.
native-dictation_model = Modèle vocal

# Context: Settings, Voice: how large the downloaded speech model is.
native-dictation_model_size = { $size } sur cet ordinateur

# Context: Settings, Voice: the speech model has to be downloaded before dictating.
native-dictation_model_missing = Nécessaire une seule fois. Fonctionne ensuite hors ligne.

# Context: Card above the microphone before the first dictation.
native-dictation_setup_title = Dicter sur cet ordinateur

# Context: Card above the microphone before the first dictation.
native-dictation_setup_body = Fonctionne hors ligne après un téléchargement. Ce que vous dites reste sur cet ordinateur.

# Context: Button that downloads the speech model.
native-dictation_download = Télécharger { $size }

# Context: Button that lets macOS download its own speech model.
native-dictation_download_system = Télécharger

# Context: Button that opens the other ways to dictate in Settings.
native-dictation_other = Autres options

# Context: While the speech model downloads.
native-dictation_downloading = Téléchargement du modèle vocal

# Context: While macOS downloads its own speech model and gives no size.
native-dictation_downloading_note = Cela peut prendre quelques minutes.

# Context: How much of the speech model has arrived, such as "120 MB of 335 MB".
native-dictation_progress = { $received } sur { $total }

# Context: The download arrived and its checksum is compared.
native-dictation_checking = Vérification du téléchargement…

# Context: Heading of the card above the microphone once the speech model is there.
native-dictation_ready_title = Prêt pour la dictée

# Context: The speech model is ready and the card above the microphone is still open.
native-dictation_ready = Appuyez sur le micro et parlez.

# Context: The card above the microphone when the person had turned dictation off.
native-dictation_off = La dictée est désactivée

# Context: Under "Dictation is off".
native-dictation_off_body = Activez-la pour parler au lieu de taper.

# Context: Button that turns dictation on again.
native-dictation_turn_on = Activer

# Context: Heading of the card above the microphone when the speech model could not be downloaded.
native-dictation_failed_title = Le téléchargement n’a pas abouti

# Context: The speech model download failed.
native-dictation_problem_connection = Vérifiez votre connexion et réessayez.

# Context: The speech model download failed.
native-dictation_problem_disk = Il n’y a pas assez d’espace sur ce disque.

# Context: The speech model download failed its checksum.
native-dictation_problem_checksum = Le fichier est arrivé endommagé. Téléchargez-le à nouveau.

# Context: The speech model download failed.
native-dictation_problem_other = Impossible d’enregistrer le modèle vocal. Réessayez.

# Context: Heading of the card above the microphone on a computer that can't run the speech model.
native-dictation_none_title = Dictez avec Codex

# Context: Nothing on this computer can turn speech into text.
native-dictation_none = Cet ordinateur ne peut pas exécuter le modèle vocal. Connectez-vous plutôt à Codex dans Agents.

# Context: Heading of the card above the microphone when this computer's Zuse is too old.
native-dictation_outdated_title = Zuse a besoin d’une mise à jour

# Context: The app is newer than the Zuse running on this computer.
native-dictation_outdated = Mettez à jour Zuse sur cet ordinateur pour dicter sans compte.

# Context: Settings, Voice: how the microphone in the message box works.
native-dictation_how = Appuyez sur le micro dans la zone de message et parlez. Appuyez à nouveau pour ajouter le texte, ou maintenez-le pendant que vous parlez.

# Context: Settings, Voice: below the name of the dictation shortcut.
native-dictation_shortcut = Appuyez pour commencer et arrêter, ou maintenez pendant que vous parlez.

# Context: Settings, Voice: title above the person's own list of words.
native-dictation_words = Vos mots

# Context: Settings, Voice: what the list of words is for.
native-dictation_words_about = Les noms et termes que la dictée doit bien écrire. Les mots qui se prononcent pareil sont aussi corrigés.

# Context: Settings, Voice: placeholder for a new word. Tokio is a programming library; keep it.
native-dictation_word_write = Ajouter un mot, par exemple Tokio

# Context: Settings, Voice: placeholder for what dictation writes instead of the word.
native-dictation_word_heard = Entendu comme (facultatif)

# Context: Settings, Voice: label of the button that removes a word from the list.
native-dictation_word_remove = Supprimer { $word }

# Context: Stands in for the computer’s name, in the middle of a sentence.
native-dictation_your_computer = votre ordinateur

# Context: Web, Settings, Voice: where dictated audio goes.
native-dictation_web_note = L’audio va uniquement à { $computer }.

# Context: Web, Settings, Voice: under the choice named after the computer.
native-dictation_web_local_note = Rapide, 14 langues. L’audio va uniquement à { $computer }.

# Context: Web: a slower speech model on the named computer.
native-dictation_web_multilingual = { $computer }, plus de langues

# Context: Web, Settings, Voice: under the slower model.
native-dictation_web_multilingual_note = Plus lent, environ 100 langues. L’audio va uniquement à { $computer }.

# Context: Web, Settings, Voice: under the choice "Codex".
native-dictation_web_codex_note = { $computer } envoie l’audio à OpenAI avec sa connexion Codex.

# Context: Web: title of the card above the microphone before the first dictation.
native-dictation_web_setup_title = Dicter avec { $computer }

# Context: Web: card above the microphone before the first dictation.
native-dictation_web_setup = Fonctionne hors ligne après un téléchargement. L’audio va uniquement à { $computer }.

# Context: Web: the speech model is ready and the card above the microphone is still open.
native-dictation_web_ready = Sélectionnez le micro et parlez.

# Context: Web: the browser app is newer than the Zuse on the computer.
native-dictation_web_outdated = Mettez à jour Zuse sur { $computer } pour dicter ici.

# Context: Web: nothing on the computer can turn speech into text.
native-dictation_web_none = { $computer } ne peut pas exécuter le modèle vocal. Vous pourrez dicter avec Codex dès qu’il y sera connecté.

# Context: Web, Settings, Voice: how large the downloaded speech model is.
native-dictation_web_model_size = { $size } sur { $computer }

# Context: Web, Settings, Voice: how the microphone works.
native-dictation_web_how = Sélectionnez le micro dans la zone de message et parlez. Sélectionnez-le à nouveau pour ajouter le texte à votre message.

# Context: The microphone button at rest.
native-dictation_start = Dicter

# Context: Web: the browser opens the microphone.
native-dictation_web_opening = Ouverture du micro…

# Context: The microphone button while listening.
native-dictation_stop = Arrêter et ajouter le texte

# Context: Web: the microphone button while the computer transcribes.
native-dictation_web_cancel = Transcription en cours. Sélectionnez pour annuler.

# Context: Web: the recording had no words.
native-dictation_web_no_speech = Aucune parole entendue.

# Context: Web: the person or browser refused the microphone.
native-dictation_web_denied = Autorisez le micro pour ce site dans votre navigateur, puis réessayez.

# Context: Web: the device has no microphone.
native-dictation_web_no_microphone = Aucun micro trouvé.

# Context: Web: the microphone could not be opened.
native-dictation_web_microphone_failed = Le micro ne s’est pas ouvert. Réessayez.

# Context: Web: the page was opened over plain HTTP.
native-dictation_web_insecure = Votre navigateur ne partage le micro qu’en HTTPS ou sur l’ordinateur lui-même.

# Context: Web: the transcription failed without a reason.
native-dictation_web_failed = La dictée n’a pas fonctionné. Votre message est inchangé.

# Context: Settings switch: underline misspelled words in the message composer.
native-spelling_check = Vérifier l’orthographe

# Context: Settings: what the spelling switch does on desktop.
native-spelling_check_detail = Souligne les mots anglais mal orthographiés dans votre message. Faites un clic droit sur un mot pour voir des suggestions. Le code, les chemins et les commandes sont ignorés.

# Context: Settings switch: fix typos while typing.
native-spelling_auto_correct = Correction automatique

# Context: Settings: what the auto-correct switch does on desktop.
native-spelling_auto_correct_detail = Corrige les fautes de frappe courantes en anglais quand vous terminez un mot. Annuler rétablit ce que vous avez saisi.

# Context: Settings: the person's own dictionary.
native-spelling_words = Mots ajoutés

# Context: Settings: what being in the person's own dictionary means.
native-spelling_words_detail = Jamais soulignés ni corrigés.

# Context: Right-click menu of a misspelled word: accept it from now on.
native-spelling_add_word = Ajouter au dictionnaire

# Context: Right-click menu of a misspelled word nothing is close to.
native-spelling_no_suggestions = Aucune suggestion

# Context: Web settings: the browser itself checks the spelling.
native-spelling_check_web_detail = Laisse votre navigateur souligner les mots mal orthographiés dans votre message.

# Context: Web settings: the browser or touch keyboard itself corrects.
native-spelling_auto_correct_web_detail = Laisse votre navigateur ou votre clavier corriger les fautes de frappe dans votre message.

# Context: Settings, before the dictionary is downloaded: what spelling does and that it needs a download, offered by the button beside it.
native-spelling_install_detail = Souligne les mots anglais mal orthographiés et corrige les fautes de frappe dans vos messages. Un dictionnaire est nécessaire. Les messages sont vérifiés sur cet ordinateur.

# Context: Settings: the spelling dictionary is being downloaded.
native-spelling_downloading = Téléchargement du dictionnaire…

# Context: Settings: saving the downloaded spelling dictionary failed.
native-spelling_download_failed = Impossible d’enregistrer le dictionnaire. Réessayez.

# Context: Settings: the downloaded dictionary, with a button to remove it.
native-spelling_dictionary = Dictionnaire anglais

# Context: Settings: the space the dictionary takes, such as 1 MB, and where checking happens.
native-spelling_dictionary_detail = Occupe { $size }. Vos messages sont vérifiés sur cet ordinateur.
