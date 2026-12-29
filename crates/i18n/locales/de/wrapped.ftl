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
wrapped-time_of_day_lead = Ihre vollste Stunde beginnt um
wrapped-pull_requests_lead = Ihre Agenten öffneten
wrapped-pull_requests_unit =
    { $count ->
        [one] Pull Request
       *[other] Pull Requests
    }
wrapped-pull_requests_detail = { $merged } bisher gemergt
wrapped-interns_lead = Ihre Interns machten
wrapped-interns_detail = { $percent } % aller Durchgänge, { $duration } Arbeit
wrapped-pass_title = Chefausweis
wrapped-pass_holder = An Sie berichten die Agenten
wrapped-review_title = Leistungsbeurteilung
wrapped-review_subject = Ihre Agenten, { $year }
wrapped-review_turns = Durchgänge
wrapped-review_chats = Chats
wrapped-days_worked = Arbeitstage
wrapped-hours_worked = Arbeitsstunden
wrapped-review_exceeds = Übertrifft die Erwartungen
wrapped-review_day_off = Hat um einen freien Tag gebeten
wrapped-tokens_lead = Ihre Agenten verarbeiteten
wrapped-tokens_unit = Token
wrapped-novels_lead = Sie schrieben
wrapped-novels_unit =
    { $novels ->
        [one] Token, etwa 1 Roman
       *[other] Token, etwa { $novels_text } Romane
    }
wrapped-novels_key =
    { $count ->
        [one] Ein Buch ist ein Roman
       *[other] Ein Buch steht für { $count_text } Romane
    }
wrapped-expenses_title = Spesenabrechnung
wrapped-expenses_subject = Ihre Token zu API-Preisen
wrapped-expenses_rest = Alles andere
wrapped-expenses_detail = Ihre Abos haben Sie vielleicht viel weniger gekostet.
wrapped-expenses_unpriced = Modelle ohne bekannten Preis fehlen hier.
wrapped-dollars = { $amount } $
wrapped-time_card = Stechkarte
wrapped-share_of_turns = { $percent } % der Durchgänge
wrapped-models_title = Modell des Jahres
wrapped-attendance_title = Anwesenheit
wrapped-attendance_unit =
    { $days ->
        [one] Tag mit Agenten bei der Arbeit
       *[other] Tage mit Agenten bei der Arbeit
    }
wrapped-attendance_streak = Längste Serie: { $days }
wrapped-attendance_busiest = Vollster Tag: { $day }
wrapped-pull_requests_stamp = Gemergt
wrapped-certificate_lead = Urkunde über Ihren Agentenstil
wrapped-receipt_turns = Durchgänge
wrapped-receipt_pull_requests = Pull Requests
wrapped-receipt_longest_turn = Längster Durchgang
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
wrapped-note_tokens = Ein Roman zählt als 90.000 Wörter. Kosten sind Schätzungen zu den Preisen der jeweiligen API.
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
wrapped-share_detail = Keine Karte zeigt Projekt- oder Computernamen. Nur die Spesenabrechnung zeigt Kosten.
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
