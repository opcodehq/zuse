# Settings, Diagnostics: sending traces and metrics to a collector of your own.

telemetry-title = 追蹤與指標
# OpenTelemetry is a name.
telemetry-description = 將每輪對話和工具呼叫的耗時、權杖數和費用傳送到你自己的 OpenTelemetry 收集器。絕不傳送提示詞、回覆和檔案名稱。這與使用情況分析無關。
telemetry-enabled = 傳送到收集器
telemetry-off = 已關閉
telemetry-ready = 已開啟。尚未傳送任何資料。
# $time is a clock time such as 14:03.
telemetry-sent = 上次傳送時間：{ $time }
# Keep OTEL_EXPORTER_OTLP_* as it is. $address is a web address.
telemetry-environment = 由這台電腦的 OTEL_EXPORTER_OTLP_* 變數設定：{ $address }
telemetry-address = 位址
# Keep OTLP/HTTP, /v1/traces and /v1/metrics as they are.
telemetry-address_detail = 收集器的 OTLP/HTTP 位址。Zuse 會加上 /v1/traces 和 /v1/metrics。
# HTTP headers.
telemetry-headers = 標頭
telemetry-headers_detail = 用於需要金鑰的收集器，格式為 名稱=值。保存在這台電腦上。
telemetry-headers_saved = 已儲存在這台電腦上。輸入即可取代。
telemetry-headers_remove = 移除
telemetry-save = 儲存
telemetry-test = 測試
telemetry-testing = 正在測試…
telemetry-tested = 收集器可以接收資料。
telemetry-problem_address = 請輸入以 http:// 或 https:// 開頭的位址。
# Keep OTEL_EXPORTER_OTLP_PROTOCOL, http/protobuf and http/json as they are.
telemetry-problem_protocol = Zuse 無法使用 OTEL_EXPORTER_OTLP_PROTOCOL 中的通訊協定。請將其設為 http/protobuf 或 http/json。
telemetry-problem_headers = 請以 名稱=值 的格式填寫標頭，並以逗號分隔。
telemetry-problem_unreachable = 此位址沒有回應。請檢查收集器是否正在執行。
telemetry-problem_timed_out = 收集器回應時間過長。
# $status is an HTTP status code such as 401.
telemetry-problem_refused = 收集器拒絕了資料（HTTP { $status }）。請檢查位址和標頭。
telemetry-problem_other = 無法傳送資料。
