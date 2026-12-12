-- Old and new API processes share the same account tombstone fence. Triggers
-- protect writers that have not yet deployed the application-side guard.
CREATE OR REPLACE FUNCTION zuse_personal_drive_write_active() RETURNS trigger
LANGUAGE plpgsql AS $function$
BEGIN
 IF NEW.owner_id LIKE 'organization:%' THEN RETURN NEW; END IF;
 -- Old writers can reach this trigger while already holding an upload row.
 -- Do not wait behind deletion's exclusive fence while deletion drains it.
 IF NOT pg_try_advisory_xact_lock_shared(hashtextextended(NEW.owner_id,65001)) THEN
  RAISE EXCEPTION 'drive_account_fence_busy' USING ERRCODE='55P03';
 END IF;
 IF to_regclass('zuse_rust_account_deletions') IS NOT NULL THEN
  IF EXISTS(SELECT 1 FROM zuse_rust_account_deletions WHERE account_id=NEW.owner_id) THEN
   RAISE EXCEPTION 'account_deleted' USING ERRCODE='23514';
  END IF;
 END IF;
 RETURN NEW;
END
$function$;

DO $triggers$
DECLARE name text;
BEGIN
 FOREACH name IN ARRAY ARRAY['zuse_drive_items','zuse_drive_uploads','zuse_drive_versions'] LOOP
  IF to_regclass(name) IS NOT NULL THEN
   EXECUTE format('DROP TRIGGER IF EXISTS zuse_personal_drive_write_active ON %I',name);
   EXECUTE format('CREATE TRIGGER zuse_personal_drive_write_active BEFORE INSERT OR UPDATE ON %I FOR EACH ROW EXECUTE FUNCTION zuse_personal_drive_write_active()',name);
  END IF;
 END LOOP;
END
$triggers$;

-- Revocation also covers old API builds that renew a pending upload by only
-- reading its row. Delete those rows under their row locks before recording
-- the final link/late-PUT deadline. The account prefix remains the cleanup key.
ALTER TABLE IF EXISTS zuse_rust_account_deletions ADD COLUMN IF NOT EXISTS drive_cleanup_after bigint;
CREATE OR REPLACE FUNCTION zuse_revoke_personal_drive_uploads() RETURNS trigger
LANGUAGE plpgsql AS $function$
BEGIN
 PERFORM pg_advisory_xact_lock(hashtextextended(NEW.account_id,65001));
 DELETE FROM zuse_drive_uploads WHERE owner_id=NEW.account_id AND committed_version IS NULL;
 NEW.drive_cleanup_after := (EXTRACT(EPOCH FROM clock_timestamp())*1000)::bigint + 720000;
 RETURN NEW;
END
$function$;

CREATE OR REPLACE FUNCTION zuse_require_personal_drive_cleanup() RETURNS trigger
LANGUAGE plpgsql AS $function$
BEGIN
 IF OLD.completed_at IS NULL AND NEW.completed_at IS NOT NULL AND array_position(OLD.done,'drive') IS NULL THEN
  RAISE EXCEPTION 'drive_cleanup_pending' USING ERRCODE='23514';
 END IF;
 RETURN NEW;
END
$function$;

DO $revocation$
DECLARE account text;
BEGIN
 IF to_regclass('zuse_rust_account_deletions') IS NULL THEN RETURN; END IF;
 DROP TRIGGER IF EXISTS zuse_require_personal_drive_cleanup ON zuse_rust_account_deletions;
 CREATE TRIGGER zuse_require_personal_drive_cleanup BEFORE UPDATE OF completed_at ON zuse_rust_account_deletions
  FOR EACH ROW EXECUTE FUNCTION zuse_require_personal_drive_cleanup();
 DROP TRIGGER IF EXISTS zuse_revoke_personal_drive_uploads ON zuse_rust_account_deletions;
 CREATE TRIGGER zuse_revoke_personal_drive_uploads BEFORE INSERT ON zuse_rust_account_deletions
  FOR EACH ROW EXECUTE FUNCTION zuse_revoke_personal_drive_uploads();
 FOR account IN SELECT account_id FROM zuse_rust_account_deletions WHERE completed_at IS NULL AND drive_cleanup_after IS NULL LOOP
  PERFORM pg_advisory_xact_lock(hashtextextended(account,65001));
  DELETE FROM zuse_drive_uploads WHERE owner_id=account AND committed_version IS NULL;
  UPDATE zuse_rust_account_deletions SET drive_cleanup_after=(EXTRACT(EPOCH FROM clock_timestamp())*1000)::bigint+720000 WHERE account_id=account;
 END LOOP;
END
$revocation$;
