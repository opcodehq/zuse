-- Direct attachment uploads: file bytes go from the app straight to object
-- storage and from there straight to the computer. PostgreSQL keeps only
-- metadata plus each file's part key, sealed with the server's key.
ALTER TABLE zuse_rust_launch_assets ADD COLUMN IF NOT EXISTS upload_key text CHECK(octet_length(upload_key)<=1024);
-- Attachment bytes no longer stage in PostgreSQL. In-flight checkpoints of the
-- older chunk path are dropped (their uploads resend), leftovers are cleared.
DELETE FROM zuse_rust_task_asset_chunks WHERE NOT ready;
UPDATE zuse_rust_task_asset_chunks SET ciphertext=NULL WHERE ciphertext IS NOT NULL;
