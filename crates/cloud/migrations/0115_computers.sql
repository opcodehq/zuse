-- One record per cloud computer: what we want, what we last saw, the one step
-- in progress and the last failure (internal-docs/foundation/one-computer-controller.md).
-- `mode` starts as 'legacy': the older code runs the computer and nothing here
-- does. 'shadow' decides beside it and only compares.
--
-- No foreign keys to api_cloud_workspaces: adding one, also NOT VALID, waits
-- for and then holds up every writer of that table. Rows without a workspace
-- are removed by the worker (`Controller::forget_old`).
CREATE TABLE zuse_rust_computers (
 workspace_id text PRIMARY KEY,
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
 -- Revision of the workspace row the facts were last read from.
 source_revision bigint,
 created_at bigint NOT NULL,
 updated_at bigint NOT NULL,
 CHECK (desired_presence <> 'awake' OR awake_until IS NOT NULL),
 CHECK (step IS NULL OR COALESCE(jsonb_typeof(step->'deadlineAt') = 'number', false)),
 CHECK ((lease_token IS NULL) = (lease_expires_at IS NULL))
);
CREATE INDEX zuse_rust_computers_due ON zuse_rust_computers (due_at) WHERE mode <> 'legacy';
-- Finished steps, for "why did this computer do that". Never read to decide.
CREATE TABLE zuse_rust_computer_steps (
 workspace_id text NOT NULL,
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
-- Which mode computers should be in. The narrowest scope wins: a computer,
-- then its account or team, then 'all'. No row: 'legacy'.
CREATE TABLE zuse_rust_computer_rollout (
 scope text NOT NULL CHECK (scope IN ('all','account','workspace')),
 scope_id text NOT NULL,
 mode text NOT NULL CHECK (mode IN ('legacy','shadow','controller')),
 updated_at bigint NOT NULL,
 PRIMARY KEY (scope, scope_id),
 CHECK ((scope = 'all') = (scope_id = ''))
);
-- One word over all of the above, for every process at once. No row: 'off',
-- every computer is run by the older code.
CREATE TABLE zuse_rust_computer_switch (
 singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
 value text NOT NULL,
 updated_at bigint NOT NULL
);
-- What the older code did beside what the controller would have done, one row
-- per thing the older code did (`reference`) and pair of answers. Kept 30 days.
CREATE TABLE zuse_rust_computer_comparisons (
 workspace_id text NOT NULL,
 reference text NOT NULL,
 legacy text NOT NULL,
 controller text NOT NULL,
 verdict text NOT NULL CHECK (verdict IN ('same','expected','different')),
 because text NOT NULL,
 times bigint NOT NULL DEFAULT 1,
 first_at bigint NOT NULL,
 last_at bigint NOT NULL,
 PRIMARY KEY (workspace_id, reference, legacy, controller)
);
CREATE INDEX zuse_rust_computer_comparisons_last ON zuse_rust_computer_comparisons (last_at);
DO $grants$
DECLARE app_role text := CASE current_schema() WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
BEGIN
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_rust_computers, zuse_rust_computer_steps, zuse_rust_computer_rollout, zuse_rust_computer_switch, zuse_rust_computer_comparisons TO %I',app_role);
 END IF;
END $grants$;
