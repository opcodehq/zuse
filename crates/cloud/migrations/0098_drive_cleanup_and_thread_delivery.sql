-- Upgrade existing Drive uploads and worker links without changing released migrations.
ALTER TABLE IF EXISTS zuse_drive_uploads ADD COLUMN IF NOT EXISTS purge_attempt_at bigint;
ALTER TABLE IF EXISTS zuse_rust_zapper_threads ADD COLUMN IF NOT EXISTS initial_delivery text NOT NULL DEFAULT '';
