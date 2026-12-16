-- The bot scopes Slack granted at the last install or reconnect, as Slack
-- returns them (comma-separated). NULL: installed before scopes were recorded,
-- so settings ask the member to reconnect.
ALTER TABLE zuse_rust_slack_installs ADD COLUMN IF NOT EXISTS granted_scopes text;
