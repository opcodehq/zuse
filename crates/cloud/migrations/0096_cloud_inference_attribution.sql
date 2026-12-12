-- Retain computer attribution after the computer is deleted.
ALTER TABLE zuse_inference_requests ADD COLUMN IF NOT EXISTS computer_id text;
