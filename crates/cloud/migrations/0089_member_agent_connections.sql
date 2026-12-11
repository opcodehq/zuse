-- Cloud agent connections belong to a member inside a workspace.
--
-- `owner_id` stays the workspace owner (a bare account id for a legacy
-- personal space, or `organization:<id>`). `member_id` is the account whose
-- own connection the row is; NULL means a shared connection that the
-- workspace's admins set up for every member (API keys).
--
-- Backfill: rows owned by a bare account id are that account's own rows in
-- its legacy personal space. Existing `organization:` rows are shared.
--
-- A server on the previous release never writes member_id. The trigger keeps
-- its personal-space rows owned by their account, and it only ever wrote API
-- keys for organizations, which are shared. So both releases can run side by
-- side while this rolls out.
ALTER TABLE cloud_agent_connections ADD COLUMN IF NOT EXISTS member_id text;

UPDATE cloud_agent_connections
   SET member_id = owner_id
 WHERE member_id IS NULL
   AND owner_id NOT LIKE 'organization:%';

CREATE OR REPLACE FUNCTION zuse_cloud_agent_connection_member()
RETURNS trigger LANGUAGE plpgsql AS $function$
BEGIN
  IF NEW.member_id IS NULL AND NEW.owner_id NOT LIKE 'organization:%' THEN
    NEW.member_id := NEW.owner_id;
  END IF;
  RETURN NEW;
END $function$;

DROP TRIGGER IF EXISTS zuse_cloud_agent_connection_member ON cloud_agent_connections;
CREATE TRIGGER zuse_cloud_agent_connection_member
BEFORE INSERT ON cloud_agent_connections
FOR EACH ROW EXECUTE FUNCTION zuse_cloud_agent_connection_member();

CREATE INDEX IF NOT EXISTS cloud_agent_connections_member_idx
    ON cloud_agent_connections(owner_id, member_id, agent, created_at);
