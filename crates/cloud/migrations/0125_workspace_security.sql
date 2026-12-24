-- Single sign-on settings and the audit log of a workspace
-- (internal-docs/workspace-accounts.md, "Single sign-on" and "Audit log").
--
-- The audit table comes from the optional migration 0074. Installing that one
-- after this one changes nothing here: it only creates what is missing.
CREATE TABLE IF NOT EXISTS zuse_workspace_audit_events (
 event_id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
 organization_id text NOT NULL, actor_id text NOT NULL, actor_membership_id text NOT NULL,
 action text NOT NULL, target_id text NOT NULL, reason text NOT NULL, created_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_workspace_audit_org_cursor ON zuse_workspace_audit_events(organization_id,event_id DESC);
-- actor_label: who it was when the actor is not an account (a failed sign-in).
-- detail: ids, names, roles, numbers and flags. Never a secret value, a token,
-- a chat title or message text.
-- source_id: the directory event a row was copied from, so it is copied once.
ALTER TABLE zuse_workspace_audit_events
 ADD COLUMN IF NOT EXISTS actor_label text,
 ADD COLUMN IF NOT EXISTS ip text,
 ADD COLUMN IF NOT EXISTS client text,
 ADD COLUMN IF NOT EXISTS detail jsonb NOT NULL DEFAULT '{}'::jsonb,
 ADD COLUMN IF NOT EXISTS source_id text;
CREATE UNIQUE INDEX IF NOT EXISTS zuse_workspace_audit_source ON zuse_workspace_audit_events(organization_id,source_id) WHERE source_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS zuse_workspace_audit_time ON zuse_workspace_audit_events(organization_id,created_at DESC,event_id DESC);
CREATE INDEX IF NOT EXISTS zuse_workspace_audit_age ON zuse_workspace_audit_events(created_at);
-- Append-only: a row never changes, and goes only when it is a year old.
CREATE OR REPLACE FUNCTION zuse_workspace_audit_append_only() RETURNS trigger LANGUAGE plpgsql AS $audit$
BEGIN
 IF TG_OP = 'DELETE' AND OLD.created_at < (extract(epoch FROM clock_timestamp())*1000)::bigint - 31536000000 THEN
  RETURN OLD;
 END IF;
 RAISE EXCEPTION 'zuse_workspace_audit_events is append-only';
END $audit$;
DROP TRIGGER IF EXISTS zuse_workspace_audit_append_only ON zuse_workspace_audit_events;
CREATE TRIGGER zuse_workspace_audit_append_only BEFORE UPDATE OR DELETE ON zuse_workspace_audit_events
 FOR EACH ROW EXECUTE FUNCTION zuse_workspace_audit_append_only();
-- What Zuse decides about single sign-on. The connection itself and its
-- secrets stay with the directory; `domains` is a copy of the workspace's
-- verified domains, so a request does not wait on the directory.
CREATE TABLE IF NOT EXISTS zuse_workspace_sso (
 organization_id text PRIMARY KEY,
 required boolean NOT NULL DEFAULT false,
 auto_join boolean NOT NULL DEFAULT false,
 default_role text NOT NULL DEFAULT 'member' CHECK(default_role IN ('member','developer')),
 domains text[] NOT NULL DEFAULT '{}',
 revision bigint NOT NULL DEFAULT 0,
 updated_by text NOT NULL,
 updated_at bigint NOT NULL,
 CHECK (NOT required OR cardinality(domains) > 0)
);
-- What the directory reported about single sign-ons, as it happened. Rows
-- with a session say in which workspace that session began; rows without one
-- say whose connection let the person in. Together they prove how a session
-- came to be, whichever workspace it is used in later. Kept for a year.
CREATE TABLE IF NOT EXISTS zuse_workspace_sso_sign_ins (
 event_id text PRIMARY KEY,
 account_id text NOT NULL,
 organization_id text NOT NULL,
 session_id text,
 at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_workspace_sso_sign_ins_session ON zuse_workspace_sso_sign_ins(session_id) WHERE session_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS zuse_workspace_sso_sign_ins_account ON zuse_workspace_sso_sign_ins(account_id,at DESC);
CREATE INDEX IF NOT EXISTS zuse_workspace_sso_sign_ins_age ON zuse_workspace_sso_sign_ins(at);
-- How far the directory's event list was read. One row.
CREATE TABLE IF NOT EXISTS zuse_workspace_event_cursor (
 singleton boolean PRIMARY KEY DEFAULT true CHECK(singleton),
 after_id text,
 started_at bigint NOT NULL,
 updated_at bigint NOT NULL
);
DO $grants$
DECLARE app_role text := CASE current_schema() WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
BEGIN
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,DELETE ON zuse_workspace_audit_events TO %I',app_role);
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON zuse_workspace_sso, zuse_workspace_sso_sign_ins, zuse_workspace_event_cursor TO %I',app_role);
 END IF;
END $grants$;
