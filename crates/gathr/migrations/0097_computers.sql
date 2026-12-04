-- Remote control: the person's other computers paired with this one, each by its endpoint id (its public key, in hex),
-- with the name and system it gave when it paired.
CREATE TABLE computers (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    system TEXT NOT NULL,
    added_ts INTEGER NOT NULL
) STRICT;
