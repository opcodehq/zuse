wrapped-title = Wrapped { $year }
wrapped-opening_lead = Ihr Jahr mit Agenten
wrapped-turns_lead = Ihre Agenten machten
wrapped-turns_unit =
    { $turns ->
        [one] Durchgang
       *[other] Durchgänge
    }
wrapped-turns_detail =
    { $chats ->
        [one] in 1 Chat
       *[other] in { $chats_text } Chats
    }, an { $days ->
        [one] 1 Tag
       *[other] { $days_text } Tagen
    }
wrapped-turns_key =
    { $count ->
        [one] Jedes Quadrat ist ein Durchgang
       *[other] Jedes Quadrat steht für { $count_text } Durchgänge
    }
wrapped-time_lead = Sie arbeiteten
wrapped-time_unit =
    { $hours ->
        [one] Stunde
       *[other] Stunden
    }
wrapped-time_days = Das sind mehr als { $days } Tage ohne Pause
wrapped-models_lead = Ihr meistgenutztes Modell
wrapped-models_detail = { $agent } übernahm { $percent } % aller Durchgänge
wrapped-busiest_day_lead = Ihr vollster Tag
wrapped-busiest_day_detail =
    { $turns ->
        [one] 1 Durchgang
       *[other] { $turns_text } Durchgänge
    } und { $duration } Agentenarbeit
wrapped-time_of_day_lead = Ihre vollste Stunde beginnt um
wrapped-time_of_day_detail = { $percent } % aller Durchgänge begannen in dieser Stunde
wrapped-longest_lead = Der längste Durchgang dauerte
wrapped-longest_detail = { $day }, mit { $model }
wrapped-streak_lead = Ihre längste Serie
wrapped-streak_unit =
    { $days ->
        [one] Tag
       *[other] Tage
    }
wrapped-streak_detail = Vom { $from } bis { $to } arbeitete jeden Tag ein Agent
wrapped-pull_requests_lead = Ihre Agenten öffneten
wrapped-pull_requests_unit =
    { $count ->
        [one] Pull Request
       *[other] Pull Requests
    }
wrapped-pull_requests_detail = { $merged } bisher gemergt
wrapped-interns_lead = Ihre Interns machten
wrapped-interns_detail = { $percent } % aller Durchgänge, { $duration } Arbeit
wrapped-style_lead = Ihr Agentenstil
wrapped-style_night = Nachteule
wrapped-style_night_reason = { $percent } % aller Durchgänge begannen zwischen 22 und 5 Uhr.
wrapped-style_weekend = Wochenendwerker
wrapped-style_weekend_reason = { $percent } % aller Durchgänge liefen am Wochenende.
wrapped-style_early = Frühaufsteher
wrapped-style_early_reason = { $percent } % aller Durchgänge begannen zwischen 5 und 9 Uhr.
wrapped-style_delegator = Delegationstalent
wrapped-style_delegator_reason = Ihre Interns übernahmen { $percent } % aller Durchgänge.
wrapped-style_explorer = Modellentdecker
wrapped-style_explorer_reason = Sie arbeiteten mit { $count } Modellen und legten sich nie fest.
wrapped-style_streak = Dauerbrenner
wrapped-style_streak_reason = { $days } Tage in Folge arbeitete ein Agent für Sie.
wrapped-style_marathon = Marathonläufer
wrapped-style_marathon_reason = Ein Durchgang lief { $duration } und durfte zu Ende laufen.
wrapped-style_shipper = Auslieferungsmaschine
wrapped-style_shipper_reason = Ihre Agenten öffneten { $count } Pull Requests.
wrapped-style_loyal = Ein-Modell-Fan
wrapped-style_loyal_reason = { $model } übernahm { $percent } % aller Durchgänge.
wrapped-style_all_rounder = Allroundtalent
wrapped-style_all_rounder_reason = Von allem etwas, das ganze Jahr lang.
wrapped-hours_minutes = { $hours } Std. { $minutes } Min.
wrapped-hours = { $hours } Std.
wrapped-minutes = { $minutes } Min.
wrapped-note_start = Gezählt ab { $day }, dem ersten Tag mit Aufzeichnungen.
wrapped-note_missing =
    { $count ->
        [one] { $names } konnte nicht gezählt werden, daher fehlen die Chats dort.
       *[other] { $names } konnten nicht gezählt werden, daher fehlen die Chats dort.
    }
wrapped-note_cloud = Chats auf Cloud-Computern sind nicht mitgezählt.
wrapped-note_time = Gleichzeitige Durchgänge sind zusammengezählt. Die Zeit, in der sie auf Sie warteten, zählt nicht.
wrapped-share_name = Zuse Wrapped { $year }
wrapped-share_hours =
    { $hours ->
        [one] Stunde Agentenarbeit
       *[other] Stunden Agentenarbeit
    }
wrapped-share_streak = längste Serie
wrapped-share_days =
    { $days ->
        [one] 1 Tag
       *[other] { $days_text } Tage
    }
wrapped-share_model = meistgenutztes Modell
wrapped-share_style = Agentenstil
wrapped-post = Mein { $year } mit Agenten, zusammengefasst von Zuse: { $url }
wrapped-open = Wrapped { $year } öffnen
wrapped-entry_title = Wrapped { $year }
wrapped-entry_detail = Ihr Jahr mit Agenten ansehen
wrapped-share_detail = Keine Karte zeigt Projektnamen, Computernamen oder Kosten.
wrapped-post_on_x = Auf X posten
wrapped-post_ready = Bild kopiert. Fügen Sie es in Ihren Beitrag ein.
wrapped-save_image = Bild speichern
wrapped-copy_image = Bild kopieren
wrapped-copied = Kopiert
wrapped-saved = Gespeichert
wrapped-save_failed = Das Bild konnte nicht gespeichert werden.
wrapped-next = Weiter
wrapped-back = Zurück
wrapped-close = Schließen
wrapped-loading = Ihr Jahr wird zusammengezählt…
wrapped-private = Auf Ihren eigenen Computern gezählt. Nichts wird hochgeladen.
wrapped-how = So wird gezählt
wrapped-empty_title = Noch zu wenig zu erzählen
wrapped-empty_detail = Wrapped braucht mindestens { $turns } Durchgänge im Jahr { $year }. Kommen Sie nach ein paar weiteren Chats wieder.
wrapped-failed_title = Ihr Jahr konnte nicht gezählt werden
wrapped-retry = Erneut versuchen
wrapped-hide = Bis nächstes Jahr ausblenden
