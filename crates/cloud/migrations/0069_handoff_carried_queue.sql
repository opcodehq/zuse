-- A cloud chat's server-queued messages move with its handoff to a device.
-- 'carried': taken out of the queue by the unfinished handoff named in
-- carried_handoff_id. The destination replays them; a failed handoff puts
-- them back as 'queued' at their old positions, and a completed one marks
-- them 'deleted'. Message text stays sealed here as before; attachment bytes
-- stay in object storage.
ALTER TABLE zuse_rust_task_command_queue ADD COLUMN IF NOT EXISTS carried_handoff_id text;
ALTER TABLE zuse_rust_task_command_queue DROP CONSTRAINT IF EXISTS zuse_rust_task_command_queue_state_check;
ALTER TABLE zuse_rust_task_command_queue ADD CONSTRAINT zuse_rust_task_command_queue_state_check CHECK(state IN ('queued','claimed','deleted','carried'));
ALTER TABLE zuse_rust_task_command_queue DROP CONSTRAINT IF EXISTS zuse_rust_task_command_queue_carried_check;
ALTER TABLE zuse_rust_task_command_queue ADD CONSTRAINT zuse_rust_task_command_queue_carried_check CHECK(state<>'carried' OR carried_handoff_id IS NOT NULL);
CREATE INDEX IF NOT EXISTS zuse_rust_task_command_queue_carried ON zuse_rust_task_command_queue(carried_handoff_id,position,queue_id) WHERE state='carried';
