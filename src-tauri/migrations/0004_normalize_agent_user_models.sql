-- Normalize legacy durable profiles to the fixed current Codex catalogue.
-- This updates only the profile model, preserving all linked identities and records.
UPDATE agent_users
SET model = 'gpt-5.6-terra'
WHERE model NOT IN ('gpt-5.6-luna', 'gpt-5.6-terra', 'gpt-5.6-sol');
