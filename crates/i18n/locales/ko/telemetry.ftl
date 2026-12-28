# Settings, Diagnostics: sending traces and metrics to a collector of your own.

telemetry-title = 트레이스와 메트릭
# OpenTelemetry is a name.
telemetry-description = 턴과 도구 호출에 걸린 시간, 토큰, 비용을 내 OpenTelemetry 수집기로 보냅니다. 프롬프트, 답변, 파일 이름은 절대 보내지 않습니다. 사용 분석과는 별개입니다.
telemetry-enabled = 수집기로 보내기
telemetry-off = 꺼짐
telemetry-ready = 켜짐. 아직 보낸 데이터가 없습니다.
# $time is a clock time such as 14:03.
telemetry-sent = 마지막 전송: { $time }
# Keep OTEL_EXPORTER_OTLP_* as it is. $address is a web address.
telemetry-environment = 이 컴퓨터의 OTEL_EXPORTER_OTLP_* 변수로 설정됨: { $address }
telemetry-address = 주소
# Keep OTLP/HTTP, /v1/traces and /v1/metrics as they are.
telemetry-address_detail = 수집기의 OTLP/HTTP 주소입니다. Zuse가 /v1/traces와 /v1/metrics를 붙입니다.
# HTTP headers.
telemetry-headers = 헤더
telemetry-headers_detail = 키가 필요한 수집기용입니다. 이름=값 형식으로 입력하세요. 이 컴퓨터에 보관됩니다.
telemetry-headers_saved = 이 컴퓨터에 저장되어 있습니다. 입력하면 바뀝니다.
telemetry-headers_remove = 제거
telemetry-save = 저장
telemetry-test = 테스트
telemetry-testing = 테스트하는 중…
telemetry-tested = 수집기가 데이터를 받습니다.
telemetry-problem_address = http:// 또는 https://로 시작하는 주소를 입력하세요.
# Keep OTEL_EXPORTER_OTLP_PROTOCOL, http/protobuf and http/json as they are.
telemetry-problem_protocol = OTEL_EXPORTER_OTLP_PROTOCOL의 프로토콜은 Zuse에서 쓸 수 없습니다. http/protobuf 또는 http/json으로 설정하세요.
telemetry-problem_headers = 헤더는 이름=값 형식으로, 쉼표로 구분해 입력하세요.
telemetry-problem_unreachable = 이 주소에서 응답이 없습니다. 수집기가 실행 중인지 확인하세요.
telemetry-problem_timed_out = 수집기의 응답이 너무 오래 걸렸습니다.
# $status is an HTTP status code such as 401.
telemetry-problem_refused = 수집기가 데이터를 거부했습니다(HTTP { $status }). 주소와 헤더를 확인하세요.
telemetry-problem_other = 데이터를 보내지 못했습니다.
