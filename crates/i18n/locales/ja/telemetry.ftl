# Settings, Diagnostics: sending traces and metrics to a collector of your own.

telemetry-title = トレースとメトリクス
# OpenTelemetry is a name.
telemetry-description = ターンとツール呼び出しの所要時間、トークン数、コストを自分の OpenTelemetry コレクターに送信します。プロンプト、返信、ファイル名は送信されません。利用状況の分析とは別の機能です。
telemetry-enabled = コレクターに送信
telemetry-off = オフ
telemetry-ready = オン。まだ何も送信していません。
# $time is a clock time such as 14:03.
telemetry-sent = 最終送信: { $time }
# Keep OTEL_EXPORTER_OTLP_* as it is. $address is a web address.
telemetry-environment = このコンピューターの OTEL_EXPORTER_OTLP_* 変数で設定されています: { $address }
telemetry-address = アドレス
# Keep OTLP/HTTP, /v1/traces and /v1/metrics as they are.
telemetry-address_detail = コレクターの OTLP/HTTP アドレスです。Zuse が /v1/traces と /v1/metrics を付け加えます。
# HTTP headers.
telemetry-headers = ヘッダー
telemetry-headers_detail = キーが必要なコレクター向けに、名前=値の形式で入力します。このコンピューターに保存されます。
telemetry-headers_saved = このコンピューターに保存されています。入力すると置き換わります。
telemetry-headers_remove = 削除
telemetry-save = 保存
telemetry-test = テスト
telemetry-testing = テスト中…
telemetry-tested = コレクターはデータを受け付けています。
telemetry-problem_address = http:// または https:// で始まるアドレスを入力してください。
# Keep OTEL_EXPORTER_OTLP_PROTOCOL, http/protobuf and http/json as they are.
telemetry-problem_protocol = OTEL_EXPORTER_OTLP_PROTOCOL のプロトコルは Zuse では使えません。http/protobuf または http/json に設定してください。
telemetry-problem_headers = ヘッダーは名前=値の形式で、カンマで区切って入力してください。
telemetry-problem_unreachable = このアドレスからの応答がありません。コレクターが動いているか確認してください。
telemetry-problem_timed_out = コレクターの応答に時間がかかりすぎました。
# $status is an HTTP status code such as 401.
telemetry-problem_refused = コレクターがデータを拒否しました（HTTP { $status }）。アドレスとヘッダーを確認してください。
telemetry-problem_other = データを送信できませんでした。
