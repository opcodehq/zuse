# Settings, Diagnostics: sending traces and metrics to a collector of your own.

telemetry-title = 跟踪和指标
# OpenTelemetry is a name.
telemetry-description = 将每轮对话和工具调用的耗时、令牌数和费用发送到你自己的 OpenTelemetry 收集器。绝不发送提示词、回复和文件名。这与使用情况分析无关。
telemetry-enabled = 发送到收集器
telemetry-off = 已关闭
telemetry-ready = 已开启。尚未发送任何数据。
# $time is a clock time such as 14:03.
telemetry-sent = 上次发送时间：{ $time }
# Keep OTEL_EXPORTER_OTLP_* as it is. $address is a web address.
telemetry-environment = 由这台电脑的 OTEL_EXPORTER_OTLP_* 变量设置：{ $address }
telemetry-address = 地址
# Keep OTLP/HTTP, /v1/traces and /v1/metrics as they are.
telemetry-address_detail = 收集器的 OTLP/HTTP 地址。Zuse 会添加 /v1/traces 和 /v1/metrics。
# HTTP headers.
telemetry-headers = 请求头
telemetry-headers_detail = 用于需要密钥的收集器，格式为 名称=值。保存在这台电脑上。
telemetry-headers_saved = 已保存在这台电脑上。输入即可替换。
telemetry-headers_remove = 移除
telemetry-save = 保存
telemetry-test = 测试
telemetry-testing = 正在测试…
telemetry-tested = 收集器可以接收数据。
telemetry-problem_address = 请输入以 http:// 或 https:// 开头的地址。
# Keep OTEL_EXPORTER_OTLP_PROTOCOL, http/protobuf and http/json as they are.
telemetry-problem_protocol = Zuse 无法使用 OTEL_EXPORTER_OTLP_PROTOCOL 中的协议。请将其设为 http/protobuf 或 http/json。
telemetry-problem_headers = 请按 名称=值 的格式填写请求头，并用逗号分隔。
telemetry-problem_unreachable = 此地址没有响应。请检查收集器是否正在运行。
telemetry-problem_timed_out = 收集器响应时间过长。
# $status is an HTTP status code such as 401.
telemetry-problem_refused = 收集器拒绝了数据（HTTP { $status }）。请检查地址和请求头。
telemetry-problem_other = 无法发送数据。
