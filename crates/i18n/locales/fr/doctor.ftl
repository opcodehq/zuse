# What `zuse doctor` reports about an installation. Keep commands, flags and product names as they are.

doctor-title_engine = Moteur
doctor-title_account = Compte
doctor-title_data_folder = Dossier de données
doctor-title_disk_space = Espace disque
doctor-title_agents = Agents
doctor-title_remote_access = Accès à distance
doctor-title_service = Service en arrière-plan
doctor-version_current = { $version }, à jour
doctor-version_available = { $version }. La version { $latest } est disponible.
doctor-version_unchecked = { $version }. Impossible de rechercher les mises à jour.
doctor-fix_download = Téléchargez-la depuis { $url }.
doctor-fix_connection = Vérifiez la connexion Internet, puis réessayez.
doctor-engine_running = En marche et répond
doctor-engine_older = La version { $version } est en marche, mais cette commande est en { $installed }.
doctor-fix_restart = Quittez Zuse et rouvrez-le pour utiliser la version la plus récente.
doctor-fix_reopen = Quittez Zuse et rouvrez-le.
doctor-engine_silent = En marche, mais ne répond pas sur le port { $port }.
doctor-fix_silent = Quittez Zuse et rouvrez-le. S'il utilise un autre port, indiquez-le avec `--ipc-port`.
doctor-engine_stopped = Arrêté
doctor-fix_open = Ouvrez Zuse ou exécutez `zuse serve`.
# $port is a port number, never locale-formatted.
doctor-port_taken = Arrêté, et un autre programme utilise le port { $port }.
doctor-fix_port = Quittez ce programme ou démarrez Zuse avec un autre `--ipc-port`.
doctor-account_in = Connecté
# An account is optional, so this is not a problem.
doctor-account_out = Non connecté. Zuse fonctionne sans compte.
doctor-account_damaged = La connexion enregistrée est illisible.
doctor-data_ready = Accessible en lecture et en écriture
doctor-data_missing = N'existe pas encore. Zuse le crée à son premier démarrage.
doctor-data_denied = Cet utilisateur ne peut pas y lire et écrire.
doctor-fix_data = Donnez à votre utilisateur l'accès au dossier, ou choisissez-en un autre avec `ZUSE_DATA_DIR`.
doctor-disk_free = { $free } libres
doctor-disk_unknown = L'espace libre est illisible.
doctor-fix_disk = Libérez de l'espace. Zuse ne peut pas enregistrer les discussions sur un disque plein.
# $version is the version of a coding agent such as Codex.
doctor-agent_ready = { $version }, connecté
doctor-agent_off = Désactivé dans les réglages
doctor-agent_signed_out = { $version }, non connecté
doctor-agent_broken = Installé, mais n'a pas démarré ou indiqué sa version.
doctor-fix_agent_broken = Réinstallez-le.
doctor-fix_sign_in = Connectez-vous depuis les réglages, sous Agents locaux.
# $names lists coding agents that this computer does not have.
doctor-agents_absent = Non installés : { $names }
doctor-agents_none = Aucun agent de code n'est installé.
doctor-fix_agents = Installez-en un depuis les réglages, sous Agents locaux.
# $command is a command to type in a terminal. Keep the backquotes.
doctor-fix_run = Exécutez `{ $command }`.
doctor-tool_missing = Non installé, ou ne démarre pas.
doctor-fix_install = Installez-le depuis { $url }.
doctor-remote_off = Désactivé. Seul cet ordinateur peut l'utiliser.
# $ways lists networks such as Local network and Tailscale. $count is the number of paired devices.
doctor-remote_on = Activé : { $ways }. Appareils associés : { $count }
doctor-remote_account = Compte Zuse
doctor-remote_waiting = Les autres appareils ne peuvent se connecter que lorsque Zuse est en marche.
doctor-remote_failed = Activé, mais les autres appareils ne peuvent pas atteindre cet ordinateur.
doctor-fix_remote = Désactivez-le puis réactivez-le dans les réglages, sous Accès à distance.
doctor-remote_unknown = Zuse n'a pas indiqué comment les autres appareils se connectent.
doctor-service_none = Non installé. Zuse fonctionne tant que l'app ou `zuse serve` est ouvert.
doctor-service_running = En marche
# The desktop app and the background service cannot run at the same time.
doctor-service_taken = Installé, mais arrêté, car Zuse est déjà ouvert.
doctor-service_stopped = Installé, mais arrêté.
doctor-service_failed = Installé, mais arrêté à cause d'une erreur.
doctor-service_unknown = Le système n'a pas indiqué s'il est en marche.
doctor-wsl_none = Non installé. Nécessaire uniquement pour les projets dans Linux.
doctor-wsl_ready = Distributions Linux : { $count }
doctor-wsl_silent = Installé, mais ne répond pas.
doctor-timeout = La réponse a pris trop de temps.
doctor-fix_timeout = Réexécutez `zuse doctor` quand l'ordinateur est moins occupé.
doctor-summary_fine = Aucun problème détecté.
# The last line of zuse doctor.
doctor-summary_problems = Problèmes : { $problems }. Avertissements : { $warnings }.
