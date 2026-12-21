-- The models an agent advertises once signed in (Antigravity), as the
-- account's own cloud computer reported them. The cloud picker lists them as
-- the local picker does; the base's curated list only covers the time before
-- the first report.
--
-- `advertised_models_epoch` is the connection's authority epoch when the list
-- was reported: a reconnect, revoke or account change bumps the epoch and so
-- retires the list without touching it.
--
-- Additive: a server on the previous release never reads or writes them.
ALTER TABLE cloud_agent_connections ADD COLUMN IF NOT EXISTS advertised_models jsonb;
ALTER TABLE cloud_agent_connections ADD COLUMN IF NOT EXISTS advertised_models_epoch bigint;
