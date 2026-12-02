-- An agent's wait with a check (`wait`): Gathr runs `check_cmd` in `folder` every 2 minutes and gives the agent a turn
-- when it passes, at `until_ts`, or after 5 looks in a row that could not run (`fails`). `last` is what the latest look
-- printed, or why it could not run. `how` stays null while it is open, then says how it ended; `woke` is the turn its
-- end opened. `cleared` hides an ended one from the chat's Background list, which the person's Clear empties.
CREATE TABLE checked_waits (
    id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL REFERENCES chats (id),
    agent_id TEXT NOT NULL,
    turn_id TEXT,
    what TEXT NOT NULL,
    check_cmd TEXT NOT NULL,
    folder TEXT NOT NULL,
    minutes INTEGER NOT NULL,
    then_do TEXT NOT NULL,
    started_ts INTEGER NOT NULL,
    until_ts INTEGER NOT NULL,
    looked_ts INTEGER,
    last TEXT,
    fails INTEGER NOT NULL DEFAULT 0,
    ended_ts INTEGER,
    how TEXT CHECK (how IN ('ready', 'timed_out', 'cant_check', 'stopped', 'done')),
    woke TEXT,
    cleared INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE INDEX checked_waits_open ON checked_waits (chat_id) WHERE ended_ts IS NULL;
CREATE INDEX checked_waits_by_chat ON checked_waits (chat_id, started_ts);
CREATE INDEX checked_waits_woke ON checked_waits (woke) WHERE woke IS NOT NULL;
