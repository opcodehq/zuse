-- Cloud bridge in team workspaces. Computers stay personal: every bridge row's
-- owner_id is the person whose computer it is. A workspace chat's commands run
-- on the computers of whoever sent the message the agent is answering.
--
-- "Allow always" now holds only in the account where it was granted: the
-- person's own chats (account_id = owner_id) or one workspace's chats
-- (account_id = 'organization:<id>'). Existing grants were all made in
-- personal chats.
ALTER TABLE api_bridge_always_grants ADD COLUMN IF NOT EXISTS account_id text;
UPDATE api_bridge_always_grants SET account_id=owner_id WHERE account_id IS NULL;
-- An API from before this migration inserts grants without the account
-- (personal chats only); they belong to the owner's own account.
CREATE OR REPLACE FUNCTION zuse_bridge_always_grant_account() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    NEW.account_id := coalesce(NEW.account_id, NEW.owner_id);
    RETURN NEW;
END $$;
DROP TRIGGER IF EXISTS bridge_always_grant_account ON api_bridge_always_grants;
CREATE TRIGGER bridge_always_grant_account BEFORE INSERT ON api_bridge_always_grants
FOR EACH ROW EXECUTE FUNCTION zuse_bridge_always_grant_account();
ALTER TABLE api_bridge_always_grants ALTER COLUMN account_id SET NOT NULL;
DO $key$
BEGIN
    IF NOT EXISTS (
        SELECT FROM pg_constraint c
        JOIN pg_attribute a ON a.attrelid=c.conrelid AND a.attnum=ANY(c.conkey)
        WHERE c.conrelid='api_bridge_always_grants'::regclass AND c.contype='p' AND a.attname='account_id'
    ) THEN
        ALTER TABLE api_bridge_always_grants DROP CONSTRAINT IF EXISTS api_bridge_always_grants_pkey;
        ALTER TABLE api_bridge_always_grants ADD PRIMARY KEY (owner_id, enrollment_id, account_id);
    END IF;
END $key$;

-- The display name of the person whose computer a workspace chat's request
-- runs on, so teammates' transcripts say whose computer it was. NULL in
-- personal chats. Display only; never an email or used for authorization.
ALTER TABLE api_bridge_requests ADD COLUMN IF NOT EXISTS owner_name text
    CHECK (owner_name IS NULL OR length(owner_name) BETWEEN 1 AND 200);
