-- Managed requests that ran on the account's unlimited plan (the Boundless
-- add-on) instead of credits: recorded for limits and usage, never held or
-- charged. Older servers never write true, so the default keeps them as is.
ALTER TABLE zuse_inference_requests ADD COLUMN IF NOT EXISTS plan_covered boolean NOT NULL DEFAULT false;
