# Settings, Diagnostics: sending traces and metrics to a collector of your own.

telemetry-title = Traces and metrics
# OpenTelemetry is a name.
telemetry-description = Send how long turns and tool calls take, tokens and cost to your own OpenTelemetry collector. Prompts, replies and file names are never sent. Usage analytics is separate.
telemetry-enabled = Send to a collector
telemetry-off = Off
telemetry-ready = On. Nothing sent yet.
# $time is a clock time such as 14:03.
telemetry-sent = Last sent at { $time }.
# Keep OTEL_EXPORTER_OTLP_* as it is. $address is a web address.
telemetry-environment = Set by this computer's OTEL_EXPORTER_OTLP_* variables: { $address }
telemetry-address = Address
# Keep OTLP/HTTP, /v1/traces and /v1/metrics as they are.
telemetry-address_detail = The collector's OTLP/HTTP address. Zuse adds /v1/traces and /v1/metrics.
# HTTP headers.
telemetry-headers = Headers
telemetry-headers_detail = For a collector that needs a key, as name=value. Kept on this computer.
telemetry-headers_saved = Saved on this computer. Type to replace them.
telemetry-headers_remove = Remove
telemetry-save = Save
telemetry-test = Test
telemetry-testing = Testing…
telemetry-tested = The collector takes the data.
telemetry-problem_address = Enter an address that starts with http:// or https://.
# Keep OTEL_EXPORTER_OTLP_PROTOCOL, http/protobuf and http/json as they are.
telemetry-problem_protocol = Zuse can't use the protocol in OTEL_EXPORTER_OTLP_PROTOCOL. Set it to http/protobuf or http/json.
telemetry-problem_headers = Write headers as name=value, with commas between them.
telemetry-problem_unreachable = Nothing answers at this address. Check that the collector is running.
telemetry-problem_timed_out = The collector took too long to answer.
# $status is an HTTP status code such as 401.
telemetry-problem_refused = The collector refused the data (HTTP { $status }). Check the address and headers.
telemetry-problem_other = The data couldn't be sent.
