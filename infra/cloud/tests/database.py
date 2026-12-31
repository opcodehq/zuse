#!/usr/bin/env python3
"""Real isolated PostgreSQL bootstrap tests. Never reads deployment credentials."""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import unittest
from unittest import mock

SCRIPT = Path(__file__).resolve().parents[1] / "database.py"
spec = importlib.util.spec_from_file_location("cloud_database", SCRIPT)
database = importlib.util.module_from_spec(spec)
spec.loader.exec_module(database)


class DatabaseBootstrapTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not all(shutil.which(binary) for binary in ("initdb", "pg_ctl", "psql")):
            raise unittest.SkipTest("PostgreSQL client/server tools required")
        cls.temporary = tempfile.TemporaryDirectory(prefix="zuse-schema-test-")
        cls.root = Path(cls.temporary.name)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            cls.port = sock.getsockname()[1]
        cls.clean_env = {key: value for key, value in os.environ.items() if not key.startswith("PG")}
        subprocess.run(["initdb", "-D", str(cls.root / "data"), "--auth=trust", "--username=zuse_test", "--no-locale"],
                       env=cls.clean_env, check=True, capture_output=True)
        subprocess.run(["pg_ctl", "-D", str(cls.root / "data"), "-l", str(cls.root / "server.log"),
                        "-o", f"-h 127.0.0.1 -p {cls.port} -k {cls.root}", "-w", "start"],
                       env=cls.clean_env, check=True, capture_output=True)
        cls.admin = f"postgresql://zuse_test@127.0.0.1:{cls.port}/postgres?sslmode=disable"

    @classmethod
    def tearDownClass(cls):
        try:
            subprocess.run(["pg_ctl", "-D", str(cls.root / "data"), "-m", "fast", "-w", "stop"],
                           env=cls.clean_env, check=True, capture_output=True)
        finally:
            cls.temporary.cleanup()

    def setUp(self):
        import uuid
        name = "bootstrap_" + uuid.uuid4().hex
        database.execute(self.admin, f'CREATE DATABASE "{name}";')
        self.url = f"postgresql://zuse_test@127.0.0.1:{self.port}/{name}?sslmode=disable"

    def test_release_manifest_contains_command_and_recreation_after_admission(self):
        expected=("0036_harness_bundles.sql","0037_user_images.sql","0038_app_role_grants.sql","0041_user_image_repositories.sql","0042_machine_versions_grants.sql","0043_work_wakeups.sql","0044_worker_due_index.sql","0045_auth_wakeups.sql","0046_plugin_wakeups.sql","0048_executor_wakeups.sql","0049_change_hints.sql","0050_archive_machine_deletion.sql","0051_archive_machine_due_cap.sql","0052_one_environment_credential.sql","0053_provider_machine_reconciliation.sql","0054_machine_minute_plans.sql","0055_device_command_approvals.sql","0056_bridge_synced_checkout.sql","0057_computer_request_hints.sql","0058_machine_setup_proposals.sql","0059_pull_request_owners.sql","0060_pull_request_owner_grants.sql","0061_agent_usage.sql","0062_automations.sql","0063_direct_attachment_uploads.sql","0064_chat_handoffs.sql","0065_account_deletions.sql","0066_provider_slugs.sql","0067_provider_connections.sql","0068_chat_handoffs_to_cloud.sql","0069_handoff_carried_queue.sql","0070_archive_retention_one_day.sql","0078_member_minute_limits.sql","0079_bridge_team_workspaces.sql","0080_retire_optional_compute_wallet.sql","0081_plugin_revocations.sql","0082_sender_usage.sql","0083_scope_pull_request_hints.sql", "0084_workspace_plugin_sharing.sql","0085_publications.sql","0086_antigravity_connections.sql","0087_publication_cascade.sql","0088_cloud_phones.sql","0089_member_agent_connections.sql","0090_personal_workspace_migrations.sql","0091_drive.sql","0092_zapper_snapshots.sql","0093_zapper_drive.sql","0094_zapper_threads.sql","0095_managed_inference.sql","0096_cloud_inference_attribution.sql","0097_plugin_schema_grants.sql","0098_drive_cleanup_and_thread_delivery.sql","0099_personal_drive_deletion_fence.sql","0100_update_attempt_history.sql","0101_update_swap_leases.sql","0102_runtime_canary.sql","0103_github_mentions.sql","0104_slack_workspaces.sql","0105_slack_cloud_zappers.sql","0106_slack_zapper_posts.sql","0107_model_usage.sql","0108_slack_granted_scopes.sql","0109_slack_channel_zappers.sql","0110_discord_zappers.sql","0111_boundless_provisioning.sql","0112_inference_plan_requests.sql","0113_zapper_proactive_channels.sql","0114_advertised_agent_models.sql","0115_computers.sql","0116_message_record.sql","0117_conversation_settings.sql","0118_message_events.sql","0119_workspace_turns.sql","0120_messages_that_join.sql","0121_github_pr_settings.sql","0122_drop_unused_tables.sql","0123_drop_first_cloud_tables.sql","0124_delivery_wakeups.sql","0125_phone_progress.sql","0126_shared_chats.sql","0126_tell_operator_alerts.sql","0127_signup_campaigns.sql")
        self.assertEqual(database.FILES[-len(expected):],expected)
        self.assertEqual(len(database.FILES),116)
        self.assertIn("0026_task_command_admission.sql",database.FILES)
        self.assertNotIn("0022_computer_recreations.sql",database.FILES)
        self.assertNotIn("0022_recreation.sql",database.FILES)

    def test_plugin_sql_migrations_cannot_drift_from_deploy_ledger(self):
        import re
        sources = database.MIGRATIONS.parent / "src"
        for path in (sources / "plugins.rs", sources / "plugins/executor.rs"):
            referenced = set(re.findall(r'include_str!\(\s*"(?:\.\./)+migrations/([^"/]+\.sql)"', path.read_text()))
            self.assertTrue(referenced <= set(database.FILES), referenced - set(database.FILES))

    def test_plugin_schema_is_managed_and_idempotent(self):
        for _ in range(2):
            database.execute(self.url, database.render("staging"))
        shape = database.execute(self.url, """
            SET search_path TO zuse_staging;
            SELECT json_build_object('sharingColumns', count(*))
            FROM information_schema.columns WHERE table_schema=current_schema()
              AND table_name='zuse_plugin_connections'
              AND column_name IN ('credential_tenant','shared_by','shared_by_subject',
                  'shared_by_name','sign_in','parent_id','sharer_departed');
        """)[-1]
        self.assertEqual(shape, {"sharingColumns": 7})

    def test_plugin_schema_adopts_prior_manual_install(self):
        from unittest.mock import patch
        plugin_files = {"0009_plugins.sql", "0084_workspace_plugin_sharing.sql", "0097_plugin_schema_grants.sql"}
        with patch.object(database, "FILES", tuple(name for name in database.FILES if name not in plugin_files)):
            database.execute(self.url, database.render("staging"))
        for name in ("0009_plugins.sql", "0084_workspace_plugin_sharing.sql"):
            database.execute(self.url, "SET search_path TO zuse_staging;\n" + (database.MIGRATIONS / name).read_text())
        for _ in range(2):
            database.execute(self.url, database.render("staging"))
        installed = database.execute(self.url, "SET search_path TO zuse_staging; SELECT json_build_object('count',count(*)) FROM zuse_cloud_schema_migrations;")[-1]
        self.assertEqual(installed["count"], len(database.FILES))

    def test_slack_schema_adopts_manual_tables_and_preserves_legacy(self):
        from unittest.mock import patch
        with patch.object(database, "FILES", database.FILES[:database.FILES.index("0104_slack_workspaces.sql")]):
            database.execute(self.url, database.render("staging"))
        # Staging may already have the two formerly optional migrations.
        for name in ("0009_slack.sql", "0010_slack_links.sql"):
            database.execute(self.url, "SET search_path TO zuse_staging;\n" + (database.MIGRATIONS / name).read_text())
        database.execute(self.url, """SET search_path TO zuse_staging;
            INSERT INTO api_slack_installations(team_id,owner_id,generation,revision,sealed) VALUES('legacy','owner','g',1,'keep');
            INSERT INTO zuse_rust_slack_installs VALUES('team','Team','bot','sealed','g');
            INSERT INTO zuse_rust_slack_members VALUES('team','user','alice','alice',NULL,'{}','r');""")
        for _ in range(2):
            database.execute(self.url, database.render("staging"))
        result = database.execute(self.url, """SET search_path TO zuse_staging;
            SELECT json_build_object('owner',(SELECT scope_owner FROM zuse_rust_slack_installs WHERE team_id='team'),
                'legacy',(SELECT sealed FROM api_slack_installations WHERE team_id='legacy'));""")[-1]
        self.assertEqual(result, {"owner": "alice", "legacy": "keep"})
        database.execute(self.url, "SET search_path TO zuse_staging;\n" + (database.MIGRATIONS / "0104_slack_workspaces.sql").read_text())

    def test_slack_upgrade_refuses_ambiguous_historical_tenant(self):
        from unittest.mock import patch
        with patch.object(database, "FILES", database.FILES[:database.FILES.index("0104_slack_workspaces.sql")]):
            database.execute(self.url, database.render("staging"))
        for name in ("0009_slack.sql", "0010_slack_links.sql"):
            database.execute(self.url, "SET search_path TO zuse_staging;\n" + (database.MIGRATIONS / name).read_text())
        database.execute(self.url, """SET search_path TO zuse_staging;
            INSERT INTO zuse_rust_slack_installs VALUES('team','Team','bot','sealed','g');
            INSERT INTO zuse_rust_slack_members VALUES('team','user-a','alice','alice',NULL,'{}','r'),('team','user-b','bob','bob',NULL,'{}','r');""")
        with self.assertRaises(ValueError):
            database.execute(self.url, database.render("staging"))
        result = database.execute(self.url, "SET search_path TO zuse_staging; SELECT json_build_object('members',count(*)) FROM zuse_rust_slack_members;")[-1]
        self.assertEqual(result, {"members": 2})

    def test_detach_removes_only_matching_requests_and_session_grants(self):
        database.execute(self.url, database.render("staging"))
        rows = database.execute(self.url, """
            SET search_path TO zuse_staging;
            ALTER TABLE api_cloud_workspaces
                DROP CONSTRAINT api_cloud_workspaces_project_id_api_cloud_projects_project_id_fk,
                DROP CONSTRAINT api_cloud_workspaces_build_id_api_cloud_project_builds_build_id_fk;
            INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,
                chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,
                next_action_at,created_at,updated_at,last_activity_at)
                SELECT w,o,'p','b','boxd',w,'chat',w,'main','ready','ready','ready',w,1,1,1,1
                FROM (VALUES ('w','a'),('w2','b')) AS hosts(w,o);
            INSERT INTO zuse_rust_task_command_policies
                SELECT workspace_id,account_id,1,'{}',1,1 FROM api_cloud_workspaces;
            INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,created_at)
                SELECT workspace_id,'chat','thread','active',1 FROM api_cloud_workspaces;
            INSERT INTO api_bridge_computers VALUES
                ('a','mac','key1','Mac','macos'),('a','linux','key2','Linux','linux'),
                ('b','mac','key3','Mac','macos');
            INSERT INTO api_bridge_attachments VALUES
                ('a','w','chat','mac'), ('a','w','chat','linux'), ('b','w2','chat','mac');
            INSERT INTO api_bridge_session_grants SELECT owner_id,workspace_id,chat_id,enrollment_id FROM api_bridge_attachments;
            INSERT INTO api_bridge_always_grants VALUES ('a','mac');
            INSERT INTO api_bridge_requests
                (request_id,owner_id,workspace_id,chat_id,enrollment_id,computer_name,
                 os_user,shell,cwd,command,timeout_ms)
                SELECT gen_random_uuid(),owner_id,workspace_id,chat_id,enrollment_id,
                    'host','me','sh','/tmp','pwd',1000 FROM api_bridge_attachments;
            DELETE FROM api_bridge_attachments
                WHERE owner_id='a' AND workspace_id='w' AND chat_id='chat' AND enrollment_id='mac';
            SELECT json_build_object(
                'requests',(SELECT count(*) FROM api_bridge_requests),
                'sessions',(SELECT count(*) FROM api_bridge_session_grants),
                'always',(SELECT count(*) FROM api_bridge_always_grants),
                'detachedPending',EXISTS(SELECT FROM api_bridge_requests WHERE owner_id='a' AND enrollment_id='mac'));
        """)
        self.assertEqual(rows[-1], {"requests": 2, "sessions": 2, "always": 1, "detachedPending": False})

        # 0056 is additive: existing attachments have no synced folder, and
        # the column only takes a bounded path.
        synced = database.execute(self.url, """
            SET search_path TO zuse_staging;
            SELECT json_build_object(
                'nullable',(SELECT is_nullable FROM information_schema.columns
                    WHERE table_schema='zuse_staging' AND table_name='api_bridge_attachments' AND column_name='synced_cwd'),
                'unset',(SELECT count(*) FROM api_bridge_attachments WHERE synced_cwd IS NULL),
                'all',(SELECT count(*) FROM api_bridge_attachments));
        """)
        self.assertEqual(synced[-1]["nullable"], "YES")
        self.assertEqual(synced[-1]["unset"], synced[-1]["all"])
        with self.assertRaises(ValueError):
            database.execute(self.url, "SET search_path TO zuse_staging; UPDATE api_bridge_attachments SET synced_cwd='';")

        after_archive = database.execute(self.url, """
            SET search_path TO zuse_staging;
            UPDATE zuse_rust_task_command_sessions SET state='archived' WHERE workspace_id='w';
            DELETE FROM api_bridge_computers WHERE owner_id='a' AND enrollment_id='mac';
            SELECT json_build_object('requests',(SELECT count(*) FROM api_bridge_requests),
                'sessions',(SELECT count(*) FROM api_bridge_session_grants),
                'always',(SELECT count(*) FROM api_bridge_always_grants));
        """)
        self.assertEqual(after_archive[-1], {"requests": 1, "sessions": 1, "always": 0})

    def test_each_desktop_app_keeps_one_credential_row(self):
        database.execute(self.url, database.render("production"))
        migration = (database.MIGRATIONS / "0052_one_environment_credential.sql").read_text()
        seed = """SET search_path TO zuse_production;
DROP INDEX api_environment_credentials_environment_unique;
INSERT INTO api_environments(environment_id,account_id,provider_kind,linked_at,environment_public_key,http_base_url,ws_base_url) VALUES
 ('env-a','user-a','desktop',1,'{}','h','w'),('env-b','user-b','desktop',1,'{}','h','w'),('env-c','user-c','desktop',1,'{}','h','w');
INSERT INTO api_environment_credentials(credential_id,environment_id,account_id,credential_hash,created_at,revoked_at) VALUES
 ('a1','env-a','user-a','h-a1',10,NULL),('a2','env-a','user-a','h-a2',30,NULL),('a3','env-a','user-a','h-a3',20,NULL),
 ('b1','env-b','user-b','h-b1',10,5),('b2','env-b','user-b','h-b2',5,NULL),
 ('c1','env-c','user-c','h-c1',7,NULL);
"""
        database.execute(self.url, seed + migration)
        rows = subprocess.run(["psql", self.url, "-X", "-q", "-t", "-A", "-c",
            "SELECT string_agg(environment_id||'='||credential_hash, ',' ORDER BY environment_id) FROM zuse_production.api_environment_credentials"],
            env=self.clean_env, check=True, capture_output=True, text=True).stdout.strip()
        self.assertEqual(rows, "env-a=h-a2,env-b=h-b2,env-c=h-c1")
        duplicate = subprocess.run(["psql", self.url, "-X", "-q", "-v", "ON_ERROR_STOP=1", "-c",
            "INSERT INTO zuse_production.api_environment_credentials VALUES ('a4','env-a','user-a','h-a4',40,NULL)"],
            env=self.clean_env, capture_output=True, text=True)
        self.assertNotEqual(duplicate.returncode, 0)
        self.assertIn("api_environment_credentials_environment_unique", duplicate.stderr)

    def test_work_triggers_notify_only_their_schema_after_commit(self):
        database.execute(self.url, database.render("production"))
        database.execute(self.url, database.render("staging"))
        sql = """SET search_path TO zuse_production;
LISTEN "zuse_cloud_work:zuse_production";
INSERT INTO zuse_rust_jobs(job_id,idempotency_key,kind,resource_id,resource_generation,payload,due_at,created_at,updated_at) VALUES('j1','k1','lifecycle','w1',1,'{}',1,1,1);
UPDATE zuse_rust_jobs SET state='running',lease_token='t',lease_expires_at=5 WHERE job_id='j1';
SELECT 'after-claim';
UPDATE zuse_rust_jobs SET state='completed',lease_token=NULL,lease_expires_at=NULL WHERE job_id='j1';
SELECT 'after-complete';
INSERT INTO zuse_staging.zuse_rust_jobs(job_id,idempotency_key,kind,resource_id,resource_generation,payload,due_at,created_at,updated_at) VALUES('j2','k2','lifecycle','w1',1,'{}',1,1,1);
SELECT 'after-other-schema';
BEGIN;
INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,created_at) VALUES('o','workspace','w1',1),('o','workspace','w2',1);
SELECT 'inside-transaction';
COMMIT;
INSERT INTO cloud_agent_connections(connection_id,owner_id,idempotency_key,request_digest,agent,method,state,created_at,updated_at) VALUES('c1','o','k','d','codex','device-code','pending',1,1);
INSERT INTO cloud_auth_operations(operation_id,owner_id,actor_id,connection_id,idempotency_key,state,expires_at,created_at,updated_at) VALUES('a1','o','o','c1','k','queued',9,1,1);
SELECT 'after-signin';
UPDATE cloud_auth_operations SET state='authorizing',lease_id='l',lease_expires_at=5 WHERE operation_id='a1';
SELECT 'after-auth-claim';
"""
        result = subprocess.run(["psql", "-X", "--no-align", "--tuples-only", "-v", "ON_ERROR_STOP=1"], input=sql,
                                env=database.connection_environment(self.url), capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = [line for line in result.stdout.splitlines() if line.strip()]
        notices = [line for line in lines if line.startswith("Asynchronous notification")]
        # Connection changes also feed the account-event outbox; look at the
        # job and outbox section first, then at the credential worker's.
        section = lines.index("COMMIT") + 2
        auth = [line for line in notices if 'payload "auth"' in line]
        notices = [line for line in lines[:section] if line in notices]
        self.assertEqual(len(notices), 2, result.stdout)
        self.assertIn('payload "jobs"', notices[0])
        self.assertIn('payload "account_events"', notices[1])
        # A new sign-in wakes the credential worker once; its claim does not.
        self.assertEqual(len(auth), 1, result.stdout)
        self.assertLess(lines.index(auth[0]), lines.index("after-signin"))
        # Claims, completions and the other schema stay silent; the outbox
        # notification arrives once, after commit.
        self.assertLess(lines.index(notices[0]), lines.index("after-claim"))
        self.assertLess(lines.index("inside-transaction"), lines.index(notices[1]))

    def test_message_work_wakes_its_loop_once_and_never_by_being_put_off(self):
        database.execute(self.url, database.render("production"))
        sql = """SET search_path TO zuse_production;
LISTEN "zuse_cloud_work:zuse_production";
INSERT INTO zuse_rust_slack_jobs(team_id,event_id,channel_id,message_ts,thread_ts,payload,next_at,created_at) VALUES('T','e1','C','1','1','p',100,1);
SELECT 'slack-added';
UPDATE zuse_rust_slack_jobs SET attempts=1,next_at=200 WHERE event_id='e1';
UPDATE zuse_rust_slack_jobs SET phase='poll',next_at=300 WHERE event_id='e1';
SELECT 'slack-put-off';
UPDATE zuse_rust_slack_jobs SET phase='finish',next_at=150 WHERE event_id='e1';
SELECT 'slack-sooner';
UPDATE zuse_rust_slack_jobs SET phase='done',next_at=0 WHERE event_id='e1';
SELECT 'slack-done';
INSERT INTO zuse_rust_discord_bots(bot_id,application_id,bot_name,credentials,generation) VALUES('b','a','n','c','g');
SELECT 'bot-added';
UPDATE zuse_rust_discord_bots SET lease_owner='h',lease_until=50 WHERE bot_id='b';
SELECT 'bot-leased';
UPDATE zuse_rust_discord_bots SET status='online' WHERE bot_id='b';
SELECT 'bot-online';
INSERT INTO zuse_rust_discord_jobs(bot_id,event_id,conversation_id,result_message,payload,phase,next_at,created_at) VALUES('b','d1','c','r','p','choose',100,1);
SELECT 'discord-undecided';
UPDATE zuse_rust_discord_jobs SET phase='queued',next_at=200 WHERE event_id='d1';
SELECT 'discord-decided';
ALTER TABLE zuse_rust_zapper_thread_reports DROP CONSTRAINT zuse_rust_zapper_thread_reports_child_workspace_fkey;
INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,created_at,due_at) VALUES('w1','c1','completed',1,100);
SELECT 'report-added';
UPDATE zuse_rust_zapper_thread_reports SET attempts=1,due_at=200 WHERE command_id='c1';
SELECT 'report-put-off';
UPDATE zuse_rust_zapper_thread_reports SET due_at=150 WHERE command_id='c1';
SELECT 'report-sooner';
"""
        result = subprocess.run(["psql", "-X", "--no-align", "--tuples-only", "-v", "ON_ERROR_STOP=1"], input=sql,
                                env=database.connection_environment(self.url), capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        heard = []
        for line in result.stdout.splitlines():
            for kind in ("slack", "discord", "intern_reports"):
                if f'payload "{kind}"' in line:
                    heard.append(kind)
            if "-" in line and not line.startswith("Asynchronous"):
                heard.append(line)
        # psql prints a notification after the statement that sent it.
        self.assertEqual(heard, [
            "slack", "slack-added", "slack-put-off", "slack", "slack-sooner", "slack-done",
            "discord", "bot-added", "bot-leased", "discord", "bot-online",
            "discord-undecided", "discord", "discord-decided",
            "intern_reports", "report-added", "report-put-off", "intern_reports", "report-sooner",
        ], result.stdout)

    def test_archive_deadline_schedules_machine_deletion_and_wakes_worker(self):
        database.execute(self.url, database.render("production"))
        # Only the workspace row matters here; skip its project/build fixtures.
        sql = """SET search_path TO zuse_production;
ALTER TABLE api_cloud_workspaces DROP CONSTRAINT api_cloud_workspaces_project_id_api_cloud_projects_project_id_fk, DROP CONSTRAINT api_cloud_workspaces_build_id_api_cloud_project_builds_build_id_fk;
INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,provider_sandbox_id,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,next_action_at,created_at,updated_at,last_activity_at) VALUES('w1','o','p','b','boxd','m1','c','s','main','main','paused','paused','paused','k',1,1,1,1);
LISTEN "zuse_cloud_work:zuse_production";
UPDATE api_cloud_workspaces SET state='archived',desired_state='archived',archive_requested_at=100,archive_delete_at=604800100 WHERE workspace_id='w1';
SELECT 'archived:'||machine_delete_due_at FROM api_cloud_workspaces;
UPDATE api_cloud_workspaces SET machine_delete_due_at=604900000 WHERE workspace_id='w1';
SELECT 'backoff:'||machine_delete_due_at FROM api_cloud_workspaces;
UPDATE api_cloud_workspaces SET status_code='archived' WHERE workspace_id='w1';
SELECT 'unrelated:'||machine_delete_due_at FROM api_cloud_workspaces;
UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',archive_requested_at=NULL,archive_delete_at=NULL WHERE workspace_id='w1';
SELECT 'unarchived:'||coalesce(machine_delete_due_at::text,'none') FROM api_cloud_workspaces;
UPDATE api_cloud_workspaces SET state='archived',desired_state='archived',archive_requested_at=200,archive_delete_at=864000200 WHERE workspace_id='w1';
SELECT 'ten-day-writer:'||machine_delete_due_at||':'||archive_delete_at FROM api_cloud_workspaces;
"""
        result = subprocess.run(["psql", "-X", "--no-align", "--tuples-only", "-v", "ON_ERROR_STOP=1"], input=sql,
                                env=database.connection_environment(self.url), capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = [line for line in result.stdout.splitlines() if line.strip()]
        self.assertIn("archived:86400100", lines)
        self.assertIn("backoff:604900000", lines)
        self.assertIn("unrelated:604900000", lines)
        self.assertIn("unarchived:none", lines)
        # A previous-release writer's ten-day deadline is capped at seven days.
        self.assertIn("ten-day-writer:86400200:864000200", lines)
        wakes = [line for line in lines if 'payload "archive_retention"' in line]
        # Each archive wakes the worker once; its own back-off stays silent.
        self.assertEqual(len(wakes), 2, result.stdout)
        self.assertLess(lines.index(wakes[0]), lines.index("archived:86400100"))

    def test_billing_and_machine_image_changes_append_one_hint_per_transaction(self):
        database.execute(self.url, database.render("production"))
        sql = """SET search_path TO zuse_production;
BEGIN;
INSERT INTO api_cloud_billing_ledger(entry_id,period_id,account_id,kind,amount_micros,source_id,occurred_at,created_at) VALUES('l1','p1','owner','provider-cost',1,'s1',1,1),('l2','p1','owner','provider-cost',1,'s2',1,1);
INSERT INTO api_entitlements(entitlement_id,account_id,kind,provider,status,created_at,updated_at) VALUES('e1','owner','cloud-workspace','polar','active',1,1);
COMMIT;
UPDATE api_entitlements SET updated_at=2 WHERE entitlement_id='e1';
UPDATE api_entitlements SET status='grace' WHERE entitlement_id='e1';
INSERT INTO cloud_machine_versions(owner_id,revision,actor_id,recipe,digest,created_at) VALUES('owner',1,'owner','{}',repeat('a',64),1);
SELECT kind||':'||resource_id||':'||payload::text FROM zuse_rust_account_event_outbox ORDER BY outbox_id;
"""
        result = subprocess.run(["psql", "-X", "--no-align", "--tuples-only", "-v", "ON_ERROR_STOP=1"], input=sql,
                                env=database.connection_environment(self.url), capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        rows = [line for line in result.stdout.splitlines() if ":" in line]
        # One billing hint for the batch, none for a timestamp-only update,
        # one for the status change; hints never carry payloads.
        self.assertEqual(rows, ["billing:p1:{}", "billing:e1:{}", "machine-image:owner:{}"], result.stdout)

    def test_fresh_staging_and_production_are_empty_isolated_and_idempotent(self):
        for environment in ("staging", "production"):
            first = database.execute(self.url, database.render(environment))[-1]
            second = database.execute(self.url, database.render(environment))[-1]
            self.assertEqual(first, second)
            self.assertEqual(first["migrationCount"], len(database.FILES))
            self.assertGreater(first["applicationTableCount"], 40)
        result = database.execute(self.url, """SELECT json_build_object(
            'staging', (SELECT count(*) FROM zuse_staging.api_cloud_workspaces),
            'production', (SELECT count(*) FROM zuse_production.api_cloud_workspaces),
            'publicTables', (SELECT count(*) FROM pg_tables WHERE schemaname='public'));
        """)[-1]
        self.assertEqual(result, {"staging": 0, "production": 0, "publicTables": 0})
        env = database.connection_environment(self.url, self.clean_env)
        env["ZUSE_CLOUD_DATABASE_URL"] = self.url
        checked = subprocess.run(["python3", str(SCRIPT), "--environment", "staging", "check"],
                                 env=env, check=True, text=True, capture_output=True)
        self.assertEqual(json.loads(checked.stdout)["environment"], "staging")

    def test_application_roles_are_isolated_from_other_environment_and_ledgers(self):
        provision_spec = importlib.util.spec_from_file_location("cloud_provision", SCRIPT.parent / "single-host/provision.py")
        provision = importlib.util.module_from_spec(provision_spec)
        provision_spec.loader.exec_module(provision)
        for environment in ("staging", "production"):
            database.execute(self.url, database.render(environment))
            name = self.url.split("/")[-1].split("?")[0]
            database.execute(self.url, provision.role_sql(environment, name, "synthetic-test-password", True))
        for environment in ("staging", "production"):
            role = f"zuse_cloud_{environment}"
            other = "zuse_production" if environment == "staging" else "zuse_staging"
            url = self.url.replace("zuse_test@", role + ":synthetic-test-password@")
            result = database.execute(url, f"SELECT json_build_object('schema',current_schema(),'otherUsage',has_schema_privilege(current_user,'{other}','USAGE'),'ledgerWrite',has_table_privilege(current_user,'zuse_cloud_schema_migrations','UPDATE'),'workspaceWrite',has_table_privilege(current_user,'api_cloud_workspaces','INSERT'),'baseWrite',has_table_privilege(current_user,'cloud_managed_bases','INSERT,UPDATE,DELETE'),'baseLockExecutable',has_function_privilege(current_user,current_schema()||'.zuse_rust_managed_base_admission_lock(text,text)','EXECUTE')); ")[-1]
            self.assertEqual(result, {"schema": f"zuse_{environment}", "otherUsage": False, "ledgerWrite": False, "workspaceWrite": True, "baseWrite": False, "baseLockExecutable": True})
            plugins = database.execute(url, "SELECT json_build_object('read',has_table_privilege(current_user,'zuse_plugin_connections','SELECT'),'write',has_table_privilege(current_user,'zuse_plugin_connections','UPDATE'),'state',has_table_privilege(current_user,'zuse_executor_state','SELECT,INSERT,UPDATE,DELETE'));")[-1]
            self.assertEqual(plugins, {"read": True, "write": True, "state": True})
            rights = database.execute(url, """SELECT json_build_object(
                'editCommand',has_column_privilege(current_user,'api_bridge_requests','command','UPDATE'),
                'decide',has_column_privilege(current_user,'api_bridge_requests','decision','UPDATE'),
                'syncedFolder',has_column_privilege(current_user,'api_bridge_attachments','synced_cwd','UPDATE'));""")[-1]
            self.assertEqual(rights, {"editCommand": False, "decide": True, "syncedFolder": True})
            cleanup = database.execute(url, """SELECT json_build_object('canDelete', bool_and(
                has_table_privilege(current_user, name, 'DELETE')))
                FROM unnest(ARRAY['zuse_drive_items','zuse_drive_versions','zuse_drive_uploads',
                                  'zuse_cloud_phone_settings','zuse_cloud_phones']) AS name;""")[-1]
            self.assertEqual(cleanup, {"canDelete": True})
            inference = database.execute(url, "SELECT json_build_object('read',has_table_privilege(current_user,'zuse_inference_requests','SELECT'),'insert',has_table_privilege(current_user,'zuse_inference_requests','INSERT'),'update',has_table_privilege(current_user,'zuse_inference_requests','UPDATE'));")[-1]
            self.assertEqual(inference, {"read": True, "insert": True, "update": True})
        key = json.loads(provision.signing_key())
        self.assertEqual(key["crv"], "Ed25519")
        self.assertEqual(len(key["d"]), 43)

    def test_checksum_drift_is_rejected(self):
        database.execute(self.url, database.render("staging"))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in database.FILES:
                shutil.copyfile(database.MIGRATIONS / name, root / name)
            with (root / database.FILES[0]).open("a") as target:
                target.write("\n-- drift\n")
            with self.assertRaisesRegex(ValueError, "zuse_schema_checksum_mismatch"):
                database.execute(self.url, database.render("staging", root))

    def test_brokeboy_optional_install_is_explicit_idempotent_and_checked(self):
        database.execute(self.url,database.render("staging"))
        role_spec=importlib.util.spec_from_file_location("billing_provision",SCRIPT.parent / "single-host/provision.py")
        provision=importlib.util.module_from_spec(role_spec)
        role_spec.loader.exec_module(provision)
        name=self.url.split("/")[-1].split("?")[0]
        role=database.execute(self.url,"SELECT json_build_object('present',EXISTS(SELECT 1 FROM pg_roles WHERE rolname='zuse_cloud_staging'));")[-1]
        database.execute(self.url,provision.role_sql("staging",name,"synthetic-test-password",not role["present"]))
        before=database.execute(self.url,"SELECT json_build_object('present',to_regclass('zuse_staging.brokeboy_customers') IS NOT NULL);")[-1]
        self.assertFalse(before["present"])
        for _ in range(2):
            database.execute(self.url,database.render_brokeboy("staging"))
        result=database.execute(self.url,"SET search_path=zuse_staging,pg_catalog; SELECT json_build_object('count',(SELECT count(*) FROM zuse_cloud_schema_migrations WHERE name='0032_brokeboy.sql'),'migrations',(SELECT json_agg(json_build_object('name',name,'sha256',sha256)) FROM zuse_cloud_schema_migrations));")[-1]
        self.assertEqual(result["count"],1)
        self.assertIn("0033_shared_credits.sql", [m["name"] for m in result["migrations"]])
        self.assertIn("0047_billing_wakeups.sql", [m["name"] for m in result["migrations"]])
        trigger=database.execute(self.url,"SELECT json_build_object('present',EXISTS(SELECT 1 FROM pg_trigger WHERE tgname='zuse_cloud_billing_hold_wake' AND tgrelid='zuse_staging.api_cloud_billing_periods'::regclass));")[-1]
        self.assertFalse(trigger["present"])
        self.assert_wallet_retired("staging")
        self.assertIn("0071_workspace_agreements.sql", [m["name"] for m in result["migrations"]])
        self.assertTrue(database.manifest_matches("staging",result["migrations"]))
        grants=database.execute(self.url,"SELECT json_build_object('billing',has_table_privilege('zuse_cloud_staging','zuse_staging.brokeboy_customers','INSERT,UPDATE,DELETE'),'requests',has_table_privilege('zuse_cloud_staging','zuse_staging.zuse_brokeboy_model_requests','INSERT,UPDATE,DELETE'),'ledger',has_table_privilege('zuse_cloud_staging','zuse_staging.zuse_cloud_schema_migrations','UPDATE'));")[-1]
        self.assertEqual(grants,{"billing":True,"requests":True,"ledger":False})
        database.execute(self.url,"UPDATE zuse_staging.zuse_cloud_schema_migrations SET sha256=repeat('0',64) WHERE name='0032_brokeboy.sql';")
        with self.assertRaisesRegex(ValueError,"zuse_schema_manifest_mismatch"):
            database.execute(self.url,database.render_brokeboy("staging"))

    def assert_wallet_retired(self, environment):
        shape = database.execute(self.url, f"""
            SET search_path TO {database.SCHEMAS[environment]}, pg_catalog;
            SELECT json_build_object(
                'retiredTables', count(*) FILTER (WHERE relname IN ('zuse_brokeboy_compute_charges',
                    'zuse_brokeboy_auto_reload', 'zuse_brokeboy_reload_attempts')),
                'modelPolicy', to_regclass('zuse_workspace_model_policy') IS NOT NULL,
                'walletColumns', (SELECT count(*) FROM pg_attribute
                    WHERE attrelid='api_cloud_billing_periods'::regclass AND NOT attisdropped
                      AND attname IN ('shared_credit_hold','shared_credit_account')))
            FROM pg_class WHERE relnamespace=current_schema()::regnamespace;
        """)[-1]
        self.assertEqual(shape, {"retiredTables": 0, "walletColumns": 0, "modelPolicy": True})

    def test_wallet_retirement_accepts_historic_optional_migrations(self):
        from unittest.mock import patch
        historical = {"0033_shared_credits.sql", "0047_billing_wakeups.sql"}
        with patch.object(database, "FILES", database.FILES[:database.FILES.index("0078_member_minute_limits.sql")]):
            database.execute(self.url, database.render("staging"))
            # Replay the original optional installer before upgrading the managed schema.
            with patch.object(database, "OPTIONAL_FILES", tuple(
                name for name in database.OPTIONAL_FILES if name < "0066_"
            )):
                sql = database.render_brokeboy("staging")
            retirement = (database.MIGRATIONS / "0080_retire_optional_compute_wallet.sql").read_text()
            database.execute(self.url, sql.replace(retirement, ""))
        for _ in range(2):
            database.execute(self.url, database.render("staging"))
            database.execute(self.url, database.render_brokeboy("staging"))
            self.assert_wallet_retired("staging")
        applied = database.execute(self.url, """
            SELECT json_build_object('migrations', json_agg(json_build_object('name',name,'sha256',sha256)))
            FROM zuse_staging.zuse_cloud_schema_migrations;
        """)[-1]["migrations"]
        self.assertTrue(database.manifest_matches("staging", applied))
        self.assertTrue(historical <= {item["name"] for item in applied})

    def test_workspace_automation_install_uses_main_receipts(self):
        database.execute(self.url, database.render("staging"))
        database.execute(self.url, database.render_brokeboy("staging", ("0076_workspace_automations.sql",)))
        result = database.execute(self.url, """
            SET search_path TO zuse_staging, pg_catalog;
            SELECT json_build_object(
                'definitions', to_regclass('zuse_workspace_automations') IS NOT NULL,
                'events', to_regclass('zuse_rust_automation_events') IS NOT NULL,
                'registrations', to_regclass('zuse_rust_automation_registrations') IS NOT NULL,
                'oldRuns', to_regclass('zuse_workspace_automation_runs') IS NOT NULL);
        """)[-1]
        self.assertEqual(result, {"definitions": True, "events": True, "registrations": True, "oldRuns": False})

    def test_failed_migration_rolls_back_entire_schema(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in database.FILES:
                shutil.copyfile(database.MIGRATIONS / name, root / name)
            with (root / database.FILES[-1]).open("a") as target:
                target.write("\nSELECT 1/0;\n")
            with self.assertRaisesRegex(ValueError, "zuse_schema_database_operation_failed"):
                database.execute(self.url, database.render("staging", root))
        result = database.execute(self.url, "SELECT json_build_object('present',EXISTS(SELECT 1 FROM pg_namespace WHERE nspname='zuse_staging'));")[-1]
        self.assertFalse(result["present"])

    def test_an_older_tree_refuses_a_newer_ledger_and_changes_nothing(self):
        # A rollback runs the older server on the newer schema. The server never
        # reads the ledger; only this tool does, and it says no without writing.
        database.execute(self.url, database.render("staging"))
        ledger = "SET search_path TO zuse_staging; SELECT json_build_object('rows',(SELECT json_agg(json_build_object('name',name,'sha256',sha256) ORDER BY name) FROM zuse_cloud_schema_migrations));"
        before = database.execute(self.url, ledger)[-1]["rows"]
        with tempfile.TemporaryDirectory() as directory, mock.patch.object(database, "FILES", database.FILES[:-1]):
            root = Path(directory)
            for name in database.FILES:
                shutil.copyfile(database.MIGRATIONS / name, root / name)
            with self.assertRaisesRegex(ValueError, "zuse_schema_unknown_migration"):
                database.execute(self.url, database.render("staging", root))
            self.assertFalse(database.manifest_matches("staging", before, root))
        self.assertEqual(database.execute(self.url, ledger)[-1]["rows"], before)
        self.assertTrue(database.manifest_matches("staging", before))

    def test_existing_unmanaged_schema_is_not_adopted(self):
        database.execute(self.url, "CREATE SCHEMA zuse_staging; CREATE TABLE zuse_staging.existing(body text); INSERT INTO zuse_staging.existing VALUES('preserve');")
        with self.assertRaisesRegex(ValueError, "zuse_schema_existing_tables_require_import_review"):
            database.execute(self.url, database.render("staging"))
        result = database.execute(self.url, "SELECT json_build_object('body',body) FROM zuse_staging.existing;")[-1]
        self.assertEqual(result["body"], "preserve")

    def test_remote_tls_required_and_inherited_pg_settings_are_removed(self):
        with self.assertRaisesRegex(ValueError, "zuse_schema_verified_tls_required"):
            database.connection_environment("postgres://user:secret@remote.example/db?sslmode=require")
        env = database.connection_environment("postgres://user:s%40fe@remote.example/db?sslmode=verify-full", {
            "PGSERVICE": "wrong", "PGOPTIONS": "-c search_path=public", "DATABASE_URL": "unrelated", "PATH": "/bin"})
        self.assertEqual(env["PGPASSWORD"], "s@fe")
        self.assertNotIn("PGSERVICE", env)
        self.assertNotIn("PGOPTIONS", env)
        self.assertNotIn("DATABASE_URL", env)


class MigrationManifestTest(unittest.TestCase):
    # Retired before the manifest existed; every newer migration must be applied by deploys.
    RETIRED = {"0022_computer_recreations.sql"}

    def test_slack_upgrade_is_required_and_old_ledgers_are_accepted(self):
        self.assertIn("0104_slack_workspaces.sql", database.FILES)
        self.assertTrue({"0009_slack.sql", "0010_slack_links.sql"} <= set(database.OPTIONAL_FILES))
        actual = database.plan("staging")["migrations"] + [item for item in database.optional_migrations() if item["name"] in ("0009_slack.sql", "0010_slack_links.sql")]
        actual = [{"name": item["name"], "sha256": item["sha256"]} for item in actual]
        self.assertTrue(database.manifest_matches("staging", actual))

    def test_every_migration_file_is_in_the_manifest(self):
        on_disk = {path.name for path in database.MIGRATIONS.glob("*.sql")}
        listed = set(database.FILES) | set(database.OPTIONAL_FILES)
        self.assertEqual(sorted(on_disk - listed - self.RETIRED), [])


if __name__ == "__main__":
    unittest.main()
