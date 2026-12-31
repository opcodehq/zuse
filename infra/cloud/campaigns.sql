-- Read-only: what each campaign link brought. Run with an operator connection:
--   SET search_path = zuse_production;
--   \i infra/cloud/campaigns.sql
-- `subscribed` started with the $1 week or a plan, `paying` has paid for a plan
-- at least once. Both are a floor: someone who clicked on one device and paid on
-- another, blocks cookies or sends Do Not Track is not here. `days_to_pay` is
-- the median from click to first plan payment.
SELECT source,
       COALESCE(medium, '-') AS medium,
       COALESCE(campaign, '-') AS campaign,
       COALESCE(content, '-') AS content,
       count(DISTINCT account_id) AS subscribed,
       count(DISTINCT account_id) FILTER (WHERE first_paid_at IS NOT NULL) AS paying,
       round((percentile_cont(0.5) WITHIN GROUP (ORDER BY first_paid_at - clicked_at) / 86400000.0)::numeric, 1) AS days_to_pay,
       to_timestamp(max(subscribed_at) / 1000.0)::date AS latest
FROM zuse_rust_signup_campaigns
GROUP BY 1, 2, 3, 4
ORDER BY paying DESC, subscribed DESC;
