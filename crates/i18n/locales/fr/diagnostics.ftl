# Settings, Diagnostics: what Zuse runs on a computer and what went wrong.

diagnostics-title = Diagnostic
diagnostics-description = Ce que Zuse exécute, et ce qui a échoué.
diagnostics-cpu = Processeur
diagnostics-memory = Mémoire
# After a percentage in large type: 49% of 12 cores.
diagnostics-of_cores =
    { $count ->
        [one] sur 1 cœur
       *[other] sur { $count } cœurs
    }
# After a size in large type: 3.1 GB of 34.4 GB.
diagnostics-of_memory = sur { $total }
diagnostics-running = En cours
diagnostics-idle = Aucun agent, terminal ou serveur de développement n'est en cours.
diagnostics-kind_zuse = L'app et ses auxiliaires
diagnostics-kind_agent = Agent
diagnostics-kind_mcp_server = Serveur MCP
# A command that a coding agent runs, such as a build.
diagnostics-kind_tool = Commande
diagnostics-kind_terminal = Terminal
diagnostics-kind_dev_server = Serveur de développement
diagnostics-kind_other = Programme
diagnostics-untitled = Discussion sans titre
diagnostics-stop = Arrêter
diagnostics-stopping = Arrêt…
# $name is what runs, such as Codex or zsh.
diagnostics-confirm = Arrêter { $name } ?
diagnostics-confirm_run = Cela met fin à l'exécution de l'agent dans cette discussion. Envoyez un message pour le relancer.
diagnostics-confirm_program = Cela ferme le terminal et met fin au programme qui s'y exécute.
diagnostics-errors = Erreurs récentes
diagnostics-checks = Vérifications
# $count is how many checks found nothing wrong.
diagnostics-checks_fine =
    { $count ->
        [one] { $count } vérification réussie
       *[other] { $count } vérifications réussies
    }
diagnostics-check_again = Vérifier à nouveau
diagnostics-checking = Vérification…
diagnostics-copy = Copier le rapport
diagnostics-copied = Rapport copié
diagnostics-measuring = Mesure…
diagnostics-offline = Cet ordinateur n'est pas connecté.
diagnostics-outdated = Mettez Zuse à jour sur cet ordinateur pour voir ce qu'il exécute.
