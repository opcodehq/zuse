-- Workspace environment: personal secrets, personal skills/instructions and
-- workspace defaults. Optional, like the other workspace tables; code checks
-- each table before use and behaves as before when it is absent.

-- A member's own value for a project secret. Delivered only to computers of
-- chats that membership started, and preferred over a shared secret with the
-- same name. Keyed by the membership incarnation, so a re-invited person never
-- inherits values bound to a removed membership.
CREATE TABLE IF NOT EXISTS zuse_workspace_personal_secrets (
    secret_id text PRIMARY KEY CHECK (secret_id ~ '^psecret_[0-9a-f]{32}$'),
    owner_id text NOT NULL,
    project_id text NOT NULL,
    user_id text NOT NULL,
    membership_id text NOT NULL,
    environment_name text NOT NULL,
    revision bigint NOT NULL CHECK (revision>0),
    ciphertext text,
    revoked_at bigint,
    created_at bigint NOT NULL,
    updated_at bigint NOT NULL,
    UNIQUE(owner_id,project_id,membership_id,environment_name),
    CHECK ((revoked_at IS NULL) = (ciphertext IS NOT NULL))
);
CREATE INDEX IF NOT EXISTS zuse_workspace_personal_secrets_member
    ON zuse_workspace_personal_secrets(owner_id,project_id,membership_id,environment_name);

-- A member's own skills and instructions, versioned like the shared recipe.
-- Added to the chats the member starts at start; never built into an image.
CREATE TABLE IF NOT EXISTS zuse_workspace_personal_machine (
    owner_id text NOT NULL,
    membership_id text NOT NULL,
    user_id text NOT NULL,
    revision bigint NOT NULL CHECK (revision>0),
    recipe jsonb NOT NULL CHECK (jsonb_typeof(recipe)='object'),
    created_at bigint NOT NULL,
    PRIMARY KEY(owner_id,membership_id,revision)
);

-- Workspace-wide defaults owners and admins choose.
CREATE TABLE IF NOT EXISTS zuse_workspace_settings (
    organization_id text PRIMARY KEY,
    revision bigint NOT NULL CHECK (revision>0),
    -- How a new cloud chat starts: private to its creator, or readable by
    -- every chat-capable member.
    new_chat_sharing text NOT NULL DEFAULT 'private' CHECK (new_chat_sharing IN ('private','workspace-view')),
    updated_by text NOT NULL,
    updated_at bigint NOT NULL
);
