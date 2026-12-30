-- Tell the operator in Slack about an alert (crates/cloud/src/slack/alerts.rs).
--
-- `told_at` is the `first_seen_at` of the opening that was told: an alert that
-- closes and opens again is told again, one that only lasts is not.
ALTER TABLE zuse_rust_operator_alerts ADD COLUMN IF NOT EXISTS told_at bigint;
-- What is recorded already is history, not news.
UPDATE zuse_rust_operator_alerts SET told_at = first_seen_at WHERE told_at IS NULL;

DROP TRIGGER IF EXISTS zuse_cloud_operator_alerts_wake ON zuse_rust_operator_alerts;
CREATE TRIGGER zuse_cloud_operator_alerts_wake
AFTER INSERT OR UPDATE OF first_seen_at ON zuse_rust_operator_alerts
FOR EACH ROW WHEN (NEW.resolved_at IS NULL
    AND (NEW.told_at IS NULL OR NEW.told_at < NEW.first_seen_at))
EXECUTE FUNCTION zuse_cloud_notify_work('slack');
