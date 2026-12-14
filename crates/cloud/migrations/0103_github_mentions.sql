-- `@zuse` on GitHub issues, and on pull requests no desktop picked up.
--
-- The webhook seals each mention into a job using only the database. The
-- pull request worker resolves the commenter to a Zuse member, starts (or
-- continues) the cloud chat for that issue, and queues replies to post back.
CREATE TABLE IF NOT EXISTS zuse_rust_github_mention_jobs (
    job_id text PRIMARY KEY CHECK(length(job_id) BETWEEN 1 AND 300),
    payload text NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    next_at bigint NOT NULL,
    created_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_rust_github_mention_jobs_due
 ON zuse_rust_github_mention_jobs(next_at);
-- The cloud chat an issue (or pull request) runs in, per Zuse account: later
-- mentions on the same issue continue that chat instead of starting another.
CREATE TABLE IF NOT EXISTS zuse_rust_github_threads (
    repository_id bigint NOT NULL CHECK(repository_id>0),
    number bigint NOT NULL CHECK(number>0),
    account_id text NOT NULL,
    actor_id text NOT NULL,
    workspace_id text NOT NULL CHECK(length(workspace_id)<=200),
    session_id text NOT NULL CHECK(length(session_id)<=200),
    created_at bigint NOT NULL,
    PRIMARY KEY(repository_id,number,account_id)
);
CREATE INDEX IF NOT EXISTS zuse_rust_github_threads_workspace
 ON zuse_rust_github_threads(workspace_id);
-- Reactions and comments waiting to be posted with the App installation.
-- Bodies are short status lines written by Zuse, never conversation content.
CREATE TABLE IF NOT EXISTS zuse_rust_github_replies (
    reply_id text PRIMARY KEY CHECK(length(reply_id) BETWEEN 1 AND 300),
    installation_id bigint NOT NULL CHECK(installation_id>0),
    repository text NOT NULL CHECK(length(repository) BETWEEN 3 AND 201),
    number bigint NOT NULL CHECK(number>0),
    pull_request boolean NOT NULL DEFAULT false,
    comment_id bigint CHECK(comment_id>0),
    kind text NOT NULL CHECK(kind IN ('comment','reaction')),
    body text NOT NULL DEFAULT '' CHECK(length(body)<=4000),
    attempts integer NOT NULL DEFAULT 0,
    next_at bigint NOT NULL,
    created_at bigint NOT NULL
);
CREATE INDEX IF NOT EXISTS zuse_rust_github_replies_due
 ON zuse_rust_github_replies(next_at);

DO $grants$
DECLARE schema_name text := current_schema(); app_role text;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.zuse_rust_github_mention_jobs, %I.zuse_rust_github_threads, %I.zuse_rust_github_replies TO %I',schema_name,schema_name,schema_name,app_role);
 END IF;
END
$grants$;
