# Settings, Diagnostics: sending traces and metrics to a collector of your own.

telemetry-title = Traces et métriques
# OpenTelemetry is a name.
telemetry-description = Envoyez la durée des tours et des appels d'outils, les tokens et le coût à votre propre collecteur OpenTelemetry. Les prompts, les réponses et les noms de fichiers ne sont jamais envoyés. Les statistiques d'utilisation sont séparées.
telemetry-enabled = Envoyer à un collecteur
telemetry-off = Désactivé
telemetry-ready = Activé. Rien n'a encore été envoyé.
# $time is a clock time such as 14:03.
telemetry-sent = Dernier envoi à { $time }.
# Keep OTEL_EXPORTER_OTLP_* as it is. $address is a web address.
telemetry-environment = Défini par les variables OTEL_EXPORTER_OTLP_* de cet ordinateur : { $address }
telemetry-address = Adresse
# Keep OTLP/HTTP, /v1/traces and /v1/metrics as they are.
telemetry-address_detail = L'adresse OTLP/HTTP du collecteur. Zuse ajoute /v1/traces et /v1/metrics.
# HTTP headers.
telemetry-headers = En-têtes
telemetry-headers_detail = Pour un collecteur qui exige une clé, sous la forme nom=valeur. Conservés sur cet ordinateur.
telemetry-headers_saved = Enregistrés sur cet ordinateur. Saisissez du texte pour les remplacer.
telemetry-headers_remove = Supprimer
telemetry-save = Enregistrer
telemetry-test = Tester
telemetry-testing = Test en cours…
telemetry-tested = Le collecteur accepte les données.
telemetry-problem_address = Saisissez une adresse qui commence par http:// ou https://.
# Keep OTEL_EXPORTER_OTLP_PROTOCOL, http/protobuf and http/json as they are.
telemetry-problem_protocol = Zuse ne peut pas utiliser le protocole de OTEL_EXPORTER_OTLP_PROTOCOL. Choisissez http/protobuf ou http/json.
telemetry-problem_headers = Écrivez les en-têtes sous la forme nom=valeur, séparés par des virgules.
telemetry-problem_unreachable = Rien ne répond à cette adresse. Vérifiez que le collecteur est en cours d'exécution.
telemetry-problem_timed_out = Le collecteur a mis trop de temps à répondre.
# $status is an HTTP status code such as 401.
telemetry-problem_refused = Le collecteur a refusé les données (HTTP { $status }). Vérifiez l'adresse et les en-têtes.
telemetry-problem_other = Les données n'ont pas pu être envoyées.
