-- A direct message is a private one-agent channel. The mapping deliberately
-- reuses the canonical channel transcript, membership, session, and job tables
-- instead of introducing a second message-delivery path.
CREATE TABLE direct_messages (
    channel_id TEXT PRIMARY KEY NOT NULL REFERENCES channels(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(channel_id) = 36
        AND substr(channel_id, 9, 1) = '-'
        AND substr(channel_id, 14, 1) = '-'
        AND substr(channel_id, 19, 1) = '-'
        AND substr(channel_id, 24, 1) = '-'
        AND length(replace(channel_id, '-', '')) = 32
        AND channel_id = lower(channel_id)
        AND channel_id NOT GLOB '*[^0-9a-f-]*'
    ),
    agent_user_id TEXT NOT NULL UNIQUE REFERENCES agent_users(id) ON UPDATE RESTRICT ON DELETE RESTRICT CHECK (
        length(agent_user_id) = 36
        AND substr(agent_user_id, 9, 1) = '-'
        AND substr(agent_user_id, 14, 1) = '-'
        AND substr(agent_user_id, 19, 1) = '-'
        AND substr(agent_user_id, 24, 1) = '-'
        AND length(replace(agent_user_id, '-', '')) = 32
        AND agent_user_id = lower(agent_user_id)
        AND agent_user_id NOT GLOB '*[^0-9a-f-]*'
    ),
    -- This foreign key guarantees the mapped agent is the channel's invited
    -- participant.
    FOREIGN KEY (channel_id, agent_user_id)
        REFERENCES channel_agent_members(channel_id, agent_user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT,
    -- A mapped direct message is always visible and runnable because its one
    -- invited agent must also retain the matching durable session.
    FOREIGN KEY (channel_id, agent_user_id)
        REFERENCES agent_sessions(channel_id, agent_user_id)
        ON UPDATE RESTRICT ON DELETE RESTRICT
);

-- A mapping can only be added after exactly its one matching membership has
-- been created. This also protects the invariant from direct SQL callers.
CREATE TRIGGER direct_messages_require_sole_member
BEFORE INSERT ON direct_messages
WHEN (
    (SELECT COUNT(*) FROM channel_agent_members WHERE channel_id = NEW.channel_id) <> 1
    OR NOT EXISTS (
        SELECT 1
        FROM channel_agent_members
        WHERE channel_id = NEW.channel_id AND agent_user_id = NEW.agent_user_id
    )
)
BEGIN
    SELECT RAISE(ABORT, 'A direct message requires one matching agent membership.');
END;

-- Direct-message creation inserts its sole membership before the mapping. Once
-- mapped, no second agent can be invited through any database caller.
CREATE TRIGGER direct_messages_reject_additional_members
BEFORE INSERT ON channel_agent_members
WHEN EXISTS (
    SELECT 1 FROM direct_messages WHERE channel_id = NEW.channel_id
)
BEGIN
    SELECT RAISE(ABORT, 'A direct message can have only one agent.');
END;
