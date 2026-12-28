# Settings, Diagnostics: sending traces and metrics to a collector of your own.

telemetry-title = Traces und Metriken
# OpenTelemetry is a name.
telemetry-description = Sende die Dauer von Durchläufen und Tool-Aufrufen, Tokens und Kosten an deinen eigenen OpenTelemetry-Collector. Prompts, Antworten und Dateinamen werden nie gesendet. Die Nutzungsanalyse ist davon getrennt.
telemetry-enabled = An einen Collector senden
telemetry-off = Aus
telemetry-ready = Ein. Noch nichts gesendet.
# $time is a clock time such as 14:03.
telemetry-sent = Zuletzt gesendet um { $time }.
# Keep OTEL_EXPORTER_OTLP_* as it is. $address is a web address.
telemetry-environment = Durch die Variablen OTEL_EXPORTER_OTLP_* dieses Computers festgelegt: { $address }
telemetry-address = Adresse
# Keep OTLP/HTTP, /v1/traces and /v1/metrics as they are.
telemetry-address_detail = Die OTLP/HTTP-Adresse des Collectors. Zuse ergänzt /v1/traces und /v1/metrics.
# HTTP headers.
telemetry-headers = Header
telemetry-headers_detail = Für einen Collector, der einen Schlüssel braucht, als name=wert. Bleiben auf diesem Computer.
telemetry-headers_saved = Auf diesem Computer gespeichert. Tippe, um sie zu ersetzen.
telemetry-headers_remove = Entfernen
telemetry-save = Speichern
telemetry-test = Testen
telemetry-testing = Wird getestet…
telemetry-tested = Der Collector nimmt die Daten an.
telemetry-problem_address = Gib eine Adresse ein, die mit http:// oder https:// beginnt.
# Keep OTEL_EXPORTER_OTLP_PROTOCOL, http/protobuf and http/json as they are.
telemetry-problem_protocol = Zuse kann das Protokoll in OTEL_EXPORTER_OTLP_PROTOCOL nicht verwenden. Setze es auf http/protobuf oder http/json.
telemetry-problem_headers = Schreibe Header als name=wert, durch Kommas getrennt.
telemetry-problem_unreachable = Unter dieser Adresse antwortet nichts. Prüfe, ob der Collector läuft.
telemetry-problem_timed_out = Der Collector hat zu lange für die Antwort gebraucht.
# $status is an HTTP status code such as 401.
telemetry-problem_refused = Der Collector hat die Daten abgelehnt (HTTP { $status }). Prüfe Adresse und Header.
telemetry-problem_other = Die Daten konnten nicht gesendet werden.
