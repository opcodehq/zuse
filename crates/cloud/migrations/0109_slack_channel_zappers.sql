-- Keep the existing UNIQUE(workspace_id,zapper_id) and its dependent posts FK.
-- Every existing channel has at most one binding, so its picker slot is 1.
ALTER TABLE zuse_rust_slack_zappers
 ADD COLUMN IF NOT EXISTS route_number integer NOT NULL DEFAULT 1 CHECK (route_number > 0);
DO $migration$
BEGIN
 IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid='zuse_rust_slack_zappers'::regclass AND conname='slack_zapper_routes_pkey') THEN
  ALTER TABLE zuse_rust_slack_zappers DROP CONSTRAINT zuse_rust_slack_zappers_pkey;
  ALTER TABLE zuse_rust_slack_zappers ADD CONSTRAINT slack_zapper_routes_pkey
   PRIMARY KEY(team_id,channel_id,route_number);
 END IF;
END $migration$;
