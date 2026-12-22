-- One record per cloud computer: what we want, what we last saw, the one step
-- in progress and the last failure (internal-docs/foundation/one-computer-controller.md).
-- Nothing writes it yet: `mode` starts as 'legacy' and the worker claims only
-- other modes.
CREATE TABLE zuse_rust_computers (
 workspace_id text PRIMARY KEY REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 generation bigint NOT NULL CHECK (generation >= 1),
 mode text NOT NULL DEFAULT 'legacy' CHECK (mode IN ('legacy','shadow','controller')),
 desired_presence text NOT NULL CHECK (desired_presence IN ('awake','asleep','archived','deleted')),
 desired_reason text NOT NULL,
 desired_revision bigint NOT NULL DEFAULT 1,
 desired_base text,
 update_urgency text NOT NULL DEFAULT 'background' CHECK (update_urgency IN ('background','now')),
 -- When the computer may sleep. Awake always has an end.
 awake_until bigint,
 observed jsonb NOT NULL DEFAULT '{}',
 step jsonb,
 failure jsonb,
 -- Read from the JSON, so a query and the controller cannot disagree.
 machine_state text GENERATED ALWAYS AS (observed#>>'{machine,value}') STORED,
 runtime_state text GENERATED ALWAYS AS (observed#>>'{runtime,value,state}') STORED,
 running_sha256 text GENERATED ALWAYS AS (observed#>>'{version,installed}') STORED,
 failure_cause text GENERATED ALWAYS AS (failure->>'cause') STORED,
 epoch bigint NOT NULL DEFAULT 0,
 lease_token text,
 lease_expires_at bigint,
 due_at bigint NOT NULL,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 CHECK (desired_presence <> 'awake' OR awake_until IS NOT NULL),
 CHECK (step IS NULL OR COALESCE(jsonb_typeof(step->'deadlineAt') = 'number', false)),
 CHECK ((lease_token IS NULL) = (lease_expires_at IS NULL))
);
CREATE INDEX zuse_rust_computers_due ON zuse_rust_computers (due_at) WHERE mode <> 'legacy';
-- Finished steps, for "why did this computer do that". Never read to decide.
CREATE TABLE zuse_rust_computer_steps (
 workspace_id text NOT NULL REFERENCES api_cloud_workspaces(workspace_id) ON DELETE CASCADE,
 step_id text NOT NULL,
 generation bigint NOT NULL,
 epoch bigint NOT NULL,
 kind text NOT NULL,
 because text NOT NULL,
 cause text,
 started_at bigint NOT NULL,
 finished_at bigint NOT NULL,
 PRIMARY KEY (workspace_id, step_id)
);
CREATE INDEX zuse_rust_computer_steps_finished ON zuse_rust_computer_steps (finished_at);
DO $grants$
DECLARE app_role text := CASE current_schema() WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
BEGIN
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_rust_computers, zuse_rust_computer_steps TO %I',app_role);
 END IF;
END $grants$;
