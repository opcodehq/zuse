-- Plugin and SDK tables may be created by either migration entry point.
DO $grants$
DECLARE schema_name text := current_schema(); app_role text; item record;
BEGIN
 app_role := CASE schema_name WHEN 'zuse_staging' THEN 'zuse_cloud_staging' WHEN 'zuse_production' THEN 'zuse_cloud_production' END;
 IF app_role IS NOT NULL AND EXISTS(SELECT 1 FROM pg_roles WHERE rolname=app_role) THEN
  FOR item IN SELECT tablename FROM pg_tables WHERE schemaname=schema_name AND (tablename LIKE 'executor\_%' OR tablename LIKE 'zuse\_plugin\_%' OR tablename='zuse_executor_state') LOOP
   EXECUTE format('GRANT SELECT,INSERT,UPDATE,DELETE ON TABLE %I.%I TO %I',schema_name,item.tablename,app_role);
  END LOOP;
  FOR item IN SELECT sequencename FROM pg_sequences WHERE schemaname=schema_name AND (sequencename LIKE 'executor\_%' OR sequencename LIKE 'zuse\_plugin\_%') LOOP
   EXECUTE format('GRANT USAGE,SELECT ON SEQUENCE %I.%I TO %I',schema_name,item.sequencename,app_role);
  END LOOP;
 END IF;
END $grants$;
