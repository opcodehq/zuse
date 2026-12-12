-- Google Antigravity as a cloud agent, signed in once per person.
--
-- Agent connections and harness bundles accept 'antigravity'; connections
-- accept the 'google-sign-in' method (the app opens Google's page and the
-- user pastes the code it shows). The pasted code travels inside the login's
-- existing sealed operation record (cloud_auth_operations.operation_ciphertext)
-- and is dropped as soon as the sign-in worker hands it to agy, so no new
-- column is needed.
--
-- Additive: a server on the previous release never writes the new values.
ALTER TABLE cloud_agent_connections DROP CONSTRAINT IF EXISTS cloud_agent_connections_agent_check;
ALTER TABLE cloud_agent_connections ADD CONSTRAINT cloud_agent_connections_agent_check
    CHECK (agent IN ('claude','codex','grok','antigravity'));
ALTER TABLE cloud_agent_connections DROP CONSTRAINT IF EXISTS cloud_agent_connections_method_check;
ALTER TABLE cloud_agent_connections ADD CONSTRAINT cloud_agent_connections_method_check
    CHECK (method IN ('api-key','setup-token','device-code','google-sign-in'));

ALTER TABLE cloud_tasks DROP CONSTRAINT IF EXISTS cloud_tasks_agent_check;
ALTER TABLE cloud_tasks ADD CONSTRAINT cloud_tasks_agent_check
    CHECK (agent IN ('claude','codex','grok','antigravity'));

ALTER TABLE zuse_rust_harness_bundles DROP CONSTRAINT IF EXISTS zuse_rust_harness_bundles_agent_check;
ALTER TABLE zuse_rust_harness_bundles ADD CONSTRAINT zuse_rust_harness_bundles_agent_check
    CHECK (agent IN ('claude','codex','grok','antigravity'));
