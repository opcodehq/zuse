-- A device's chat moving to a cloud computer. Additive: existing rows move a
-- cloud chat to a device. Still metadata only; checkpoint bytes go from the
-- device straight to object storage and from there straight to the computer.
ALTER TABLE zuse_rust_chat_handoffs ADD COLUMN IF NOT EXISTS direction text NOT NULL DEFAULT 'to-device';
ALTER TABLE zuse_rust_chat_handoffs DROP CONSTRAINT IF EXISTS zuse_rust_chat_handoffs_direction_check;
ALTER TABLE zuse_rust_chat_handoffs ADD CONSTRAINT zuse_rust_chat_handoffs_direction_check CHECK(direction IN ('to-device','to-cloud'));
-- The device and its chat a to-cloud move came from, for a move back.
ALTER TABLE zuse_rust_chat_handoffs ADD COLUMN IF NOT EXISTS source_device_id text;
ALTER TABLE zuse_rust_chat_handoffs ADD COLUMN IF NOT EXISTS source_chat_id text;
