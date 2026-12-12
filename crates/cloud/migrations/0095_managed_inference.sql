-- Execution fence and content-free accounting for managed model requests.
CREATE TABLE IF NOT EXISTS zuse_inference_requests (
 account_id text NOT NULL,
 request_id text NOT NULL,
 chat_id text NOT NULL,
 model text NOT NULL,
 price_version text NOT NULL,
 upstream_request_id text,
 estimate_micros bigint NOT NULL CHECK(estimate_micros > 0),
 state text NOT NULL CHECK(state IN ('reserving','reservation_unknown','admission_retired','dispatching','streaming','settling','releasing','settled','released','reconciliation')),
 input_tokens bigint,
 output_tokens bigint,
 actual_micros bigint,
 created_at bigint NOT NULL,
 next_attempt_at bigint NOT NULL DEFAULT 0,
 PRIMARY KEY(account_id,request_id)
);
CREATE INDEX IF NOT EXISTS zuse_inference_requests_pending ON zuse_inference_requests(next_attempt_at,created_at) WHERE state NOT IN ('settled','released');
CREATE INDEX IF NOT EXISTS zuse_inference_requests_account_time ON zuse_inference_requests(account_id,created_at);
CREATE INDEX IF NOT EXISTS zuse_inference_requests_account_active ON zuse_inference_requests(account_id) WHERE state IN ('reserving','dispatching','streaming');
DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
 EXECUTE format('GRANT SELECT,INSERT,UPDATE ON TABLE %I.zuse_inference_requests TO %I',schema_name,app_role);
 END IF;
END $grants$;
