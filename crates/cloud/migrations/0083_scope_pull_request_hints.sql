-- Pull-request hints carry the owning cloud chat so replay can apply its ACL.
CREATE OR REPLACE FUNCTION zuse_rust_pull_request_hint() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $body$
DECLARE item jsonb; tenant text; chat text; computer text;
BEGIN
    IF TG_OP='DELETE' THEN item:=to_jsonb(OLD); ELSE item:=to_jsonb(NEW); END IF;
    tenant:=item->>'account_id';
    IF TG_TABLE_NAME='zuse_rust_pull_request_inbox' THEN
        SELECT chat_key,workspace_id INTO chat,computer
        FROM zuse_rust_pull_request_owners
        WHERE account_id=tenant AND repository_id=(item->>'repository_id')::bigint
            AND number=(item->>'number')::bigint;
    ELSE
        chat:=item->>'chat_key';
        computer:=item->>'workspace_id';
    END IF;
    IF chat IS NULL OR (tenant LIKE 'organization:%' AND computer IS NULL) THEN
        RETURN NULL;
    END IF;
    INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at)
    SELECT tenant,'pull-request',chat,computer,'{}'::jsonb,(extract(epoch FROM clock_timestamp())*1000)::bigint
    WHERE NOT EXISTS (
        SELECT FROM zuse_rust_account_event_outbox o
        WHERE o.owner_id=tenant AND o.kind='pull-request'
           AND o.workspace_id IS NOT DISTINCT FROM computer
           AND o.xmin::text=(txid_current()%4294967296)::text
    );
    RETURN NULL;
END $body$;

DROP TRIGGER IF EXISTS zuse_rust_pull_request_owner_hints ON zuse_rust_pull_request_owners;
CREATE TRIGGER zuse_rust_pull_request_owner_hints
AFTER INSERT OR DELETE ON zuse_rust_pull_request_owners
FOR EACH ROW EXECUTE FUNCTION zuse_rust_pull_request_hint();

DROP TRIGGER IF EXISTS zuse_rust_pull_request_owner_update_hints ON zuse_rust_pull_request_owners;
CREATE TRIGGER zuse_rust_pull_request_owner_update_hints
AFTER UPDATE ON zuse_rust_pull_request_owners
FOR EACH ROW WHEN ((NEW.chat_key,NEW.title,NEW.state,NEW.draft,NEW.checks,NEW.policy,NEW.head_ref,NEW.workspace_id)
    IS DISTINCT FROM (OLD.chat_key,OLD.title,OLD.state,OLD.draft,OLD.checks,OLD.policy,OLD.head_ref,OLD.workspace_id))
EXECUTE FUNCTION zuse_rust_pull_request_hint();

DROP TRIGGER IF EXISTS zuse_rust_pull_request_inbox_hints ON zuse_rust_pull_request_inbox;
CREATE TRIGGER zuse_rust_pull_request_inbox_hints
AFTER INSERT ON zuse_rust_pull_request_inbox
FOR EACH ROW EXECUTE FUNCTION zuse_rust_pull_request_hint();
