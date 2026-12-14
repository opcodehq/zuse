-- Runtime publication uses the same explicit staging -> canary -> stable steps
-- as CLI bundles. Stable deployments offer canary only to configured accounts.
ALTER TABLE zuse_rust_runtime_releases DROP CONSTRAINT zuse_rust_runtime_releases_state_check;
ALTER TABLE zuse_rust_runtime_releases ADD CONSTRAINT zuse_rust_runtime_releases_state_check
 CHECK (state IN ('candidate','staging','canary','stable','retired'));
