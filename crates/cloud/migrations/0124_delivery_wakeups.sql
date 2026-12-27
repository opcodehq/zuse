-- Wake the loops that carry messages between Interns and people.
--
-- Slack and Discord delivery looked for work every 2 seconds and the runtime
-- worker looked for Intern thread reports every second, day and night. They
-- now sleep until their next known due time, and these triggers (function
-- from 0043) tell them of work that appeared or became due earlier. A step
-- that puts its own work off never wakes itself.
DROP TRIGGER IF EXISTS zuse_cloud_slack_jobs_insert_wake ON zuse_rust_slack_jobs;
CREATE TRIGGER zuse_cloud_slack_jobs_insert_wake
AFTER INSERT ON zuse_rust_slack_jobs
FOR EACH ROW WHEN (NEW.phase NOT IN ('done', 'dead'))
EXECUTE FUNCTION zuse_cloud_notify_work('slack');

DROP TRIGGER IF EXISTS zuse_cloud_slack_jobs_wake ON zuse_rust_slack_jobs;
CREATE TRIGGER zuse_cloud_slack_jobs_wake
AFTER UPDATE OF next_at, phase ON zuse_rust_slack_jobs
FOR EACH ROW WHEN (NEW.phase NOT IN ('done', 'dead')
    AND (NEW.next_at < OLD.next_at OR OLD.phase IN ('done', 'dead')))
EXECUTE FUNCTION zuse_cloud_notify_work('slack');

DROP TRIGGER IF EXISTS zuse_cloud_discord_jobs_insert_wake ON zuse_rust_discord_jobs;
CREATE TRIGGER zuse_cloud_discord_jobs_insert_wake
AFTER INSERT ON zuse_rust_discord_jobs
FOR EACH ROW WHEN (NEW.phase NOT IN ('done', 'dead', 'choose'))
EXECUTE FUNCTION zuse_cloud_notify_work('discord');

DROP TRIGGER IF EXISTS zuse_cloud_discord_jobs_wake ON zuse_rust_discord_jobs;
CREATE TRIGGER zuse_cloud_discord_jobs_wake
AFTER UPDATE OF next_at, phase ON zuse_rust_discord_jobs
FOR EACH ROW WHEN (NEW.phase NOT IN ('done', 'dead', 'choose')
    AND (NEW.next_at < OLD.next_at OR OLD.phase IN ('done', 'dead', 'choose')))
EXECUTE FUNCTION zuse_cloud_notify_work('discord');

-- A bot that was added, removed, turned on or off, or given a new token.
DROP TRIGGER IF EXISTS zuse_cloud_discord_bots_wake ON zuse_rust_discord_bots;
CREATE TRIGGER zuse_cloud_discord_bots_wake
AFTER INSERT OR DELETE ON zuse_rust_discord_bots
FOR EACH ROW EXECUTE FUNCTION zuse_cloud_notify_work('discord');

DROP TRIGGER IF EXISTS zuse_cloud_discord_bots_change_wake ON zuse_rust_discord_bots;
CREATE TRIGGER zuse_cloud_discord_bots_change_wake
AFTER UPDATE OF status, generation ON zuse_rust_discord_bots
FOR EACH ROW WHEN (NEW.status IS DISTINCT FROM OLD.status
    OR NEW.generation IS DISTINCT FROM OLD.generation)
EXECUTE FUNCTION zuse_cloud_notify_work('discord');

DROP TRIGGER IF EXISTS zuse_cloud_intern_reports_insert_wake ON zuse_rust_zapper_thread_reports;
CREATE TRIGGER zuse_cloud_intern_reports_insert_wake
AFTER INSERT ON zuse_rust_zapper_thread_reports
FOR EACH ROW EXECUTE FUNCTION zuse_cloud_notify_work('intern_reports');

DROP TRIGGER IF EXISTS zuse_cloud_intern_reports_wake ON zuse_rust_zapper_thread_reports;
CREATE TRIGGER zuse_cloud_intern_reports_wake
AFTER UPDATE OF due_at ON zuse_rust_zapper_thread_reports
FOR EACH ROW WHEN (NEW.due_at < OLD.due_at)
EXECUTE FUNCTION zuse_cloud_notify_work('intern_reports');
