wrapped-title = Wrapped { $year }
wrapped-opening_lead = Votre année avec les agents
wrapped-opening_detail = Du { $from } au { $to }
wrapped-turns_lead = Vos agents ont effectué
wrapped-turns_unit =
    { $turns ->
        [one] tour
       *[other] tours
    }
wrapped-turns_detail =
    { $chats ->
        [one] dans 1 chat
       *[other] dans { $chats_text } chats
    }, sur { $days ->
        [one] 1 jour
       *[other] { $days_text } jours
    }
wrapped-time_lead = Ils ont travaillé
wrapped-time_unit =
    { $hours ->
        [one] heure
       *[other] heures
    }
wrapped-time_detail = Les tours exécutés en même temps sont additionnés. Le temps passé à vous attendre n'est pas compté.
wrapped-models_lead = Le modèle que vous avez le plus utilisé
wrapped-models_detail = { $agent } a effectué { $percent } % des tours
wrapped-busiest_day_lead = Votre journée la plus chargée
wrapped-busiest_day_detail =
    { $turns ->
        [one] 1 tour
       *[other] { $turns_text } tours
    } et { $duration } de travail des agents
wrapped-time_of_day_lead = Votre heure la plus chargée commence à
wrapped-time_of_day_detail = { $percent } % des tours ont commencé pendant cette heure
wrapped-longest_lead = Le tour le plus long a duré
wrapped-longest_detail = { $day }, avec { $model }
wrapped-streak_lead = Votre plus longue série
wrapped-streak_unit =
    { $days ->
        [one] jour
       *[other] jours
    }
wrapped-streak_detail = Un agent a travaillé chaque jour du { $from } au { $to }
wrapped-pull_requests_lead = Vos agents ont ouvert
wrapped-pull_requests_unit =
    { $count ->
        [one] demande de fusion
       *[other] demandes de fusion
    }
wrapped-pull_requests_detail = { $merged } fusionnées à ce jour
wrapped-interns_lead = Vos Interns ont effectué
wrapped-interns_detail = { $percent } % des tours, { $duration } de travail
wrapped-hours_minutes = { $hours } h { $minutes } min
wrapped-hours = { $hours } h
wrapped-minutes = { $minutes } min
wrapped-note_start = Compté à partir du { $day }, premier jour enregistré.
wrapped-note_missing =
    { $count ->
        [one] { $names } n'a pas pu être compté, ses chats manquent donc.
       *[other] { $names } n'ont pas pu être comptés, leurs chats manquent donc.
    }
wrapped-note_cloud = Les chats sur les ordinateurs cloud ne sont pas comptés.
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
        [one] heure de travail d'agent
       *[other] heures de travail d'agent
    }
wrapped-share_turns =
    { $turns ->
        [one] tour
       *[other] tours
    }
wrapped-share_streak = plus longue série
wrapped-share_days =
    { $days ->
        [one] 1 jour
       *[other] { $days_text } jours
    }
wrapped-share_pull_requests =
    { $count ->
        [one] demande de fusion
       *[other] demandes de fusion
    }
wrapped-share_model = modèle le plus utilisé
wrapped-open = Ouvrir Wrapped { $year }
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = Voir votre année avec les agents
wrapped-share_title = Partagez votre année
wrapped-share_detail = L'image ne contient ni nom de projet, ni nom d'ordinateur, ni coût.
wrapped-save_image = Enregistrer l'image
wrapped-copy_image = Copier l'image
wrapped-copied = Copiée
wrapped-saved = Enregistrée
wrapped-save_failed = L'image n'a pas pu être enregistrée.
wrapped-next = Suivant
wrapped-back = Retour
wrapped-close = Fermer
wrapped-loading = Calcul de votre année…
wrapped-private = Compté sur vos propres ordinateurs. Rien n'est envoyé.
wrapped-empty_title = Pas encore assez à raconter
wrapped-empty_detail = Wrapped a besoin d'au moins { $turns } tours en { $year }. Revenez après quelques chats de plus.
wrapped-failed_title = Votre année n'a pas pu être comptée
wrapped-retry = Réessayer
wrapped-hide = Masquer jusqu'à l'année prochaine
