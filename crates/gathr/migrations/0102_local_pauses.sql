-- Local inference pauses keep independent manual and automatic reasons.
CREATE TABLE pauses_next (
    scope TEXT NOT NULL CHECK (scope IN ('app', 'chat', 'agent', 'local')),
    target TEXT NOT NULL,
    since_ts INTEGER NOT NULL,
    quiet_ts INTEGER,
    stopped INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scope, target)
) STRICT;
INSERT INTO pauses_next SELECT * FROM pauses;
DROP TABLE pauses;
ALTER TABLE pauses_next RENAME TO pauses;
