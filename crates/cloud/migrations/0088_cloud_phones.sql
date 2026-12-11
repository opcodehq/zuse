-- Cloud phones: Revyl iOS simulators and Android emulators started by Zuse cloud for
-- a workspace's chats. A phone bills Zuse credit per minute while running
-- (ledger kind 'phone-time'), or the workspace's own Revyl account when an admin
-- connected a key. The key is sealed under cloud-phone-key:{owner}:{epoch}; only
-- its last characters are readable.
CREATE TABLE IF NOT EXISTS zuse_cloud_phone_settings (
 owner_id text PRIMARY KEY,
 enabled boolean NOT NULL DEFAULT true,
 sealed_key text,
 key_epoch bigint NOT NULL DEFAULT 0,
 key_hint text,
 updated_at bigint NOT NULL,
 updated_by text,
 CHECK((sealed_key IS NULL)=(key_hint IS NULL))
);

-- One row per started phone. A stop ends billing at once ('stopping'); the worker
-- keeps asking Revyl to stop it until Revyl confirms ('stopped'). Credit is
-- settled once per phone, recorded in settled_at.
CREATE TABLE IF NOT EXISTS zuse_cloud_phones (
 phone_id text PRIMARY KEY,
 owner_id text NOT NULL,
 actor_id text NOT NULL,
 chat_id text NOT NULL,
 workspace_id text,
 platform text NOT NULL CHECK(platform IN ('ios','android')),
 model text NOT NULL,
 os_version text NOT NULL,
 billing text NOT NULL CHECK(billing IN ('credits','own-key')),
 key_epoch bigint,
 run_id text,
 session_id text,
 state text NOT NULL CHECK(state IN ('starting','running','stopping','stopped','failed')),
 error text,
 screen_width integer,
 screen_height integer,
 created_at bigint NOT NULL,
 ready_at bigint,
 ended_at bigint,
 deadline_at bigint NOT NULL,
 stop_attempts integer NOT NULL DEFAULT 0,
 next_stop_at bigint,
 settled_at bigint,
 CHECK(state IN ('starting','running') OR ended_at IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS zuse_cloud_phones_live ON zuse_cloud_phones(owner_id) WHERE state IN ('starting','running');
CREATE INDEX IF NOT EXISTS zuse_cloud_phones_deadline ON zuse_cloud_phones(deadline_at) WHERE state IN ('starting','running');
CREATE INDEX IF NOT EXISTS zuse_cloud_phones_stopping ON zuse_cloud_phones(next_stop_at) WHERE state='stopping';
CREATE INDEX IF NOT EXISTS zuse_cloud_phones_unsettled ON zuse_cloud_phones(ended_at) WHERE settled_at IS NULL AND billing='credits' AND ended_at IS NOT NULL;

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_cloud_phone_settings TO %I',schema_name,app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_cloud_phones TO %I',schema_name,app_role);
 END IF;
END
$grants$;
