-- An account's engine is checked in Rust, so `accounts` is made again without 0003's CHECK on it: the next engine
-- then needs no rebuild. Each account keeps its row, its kind and its index; `agents`, removed agents and pauses
-- point at `accounts` by name and find the new one (foreign keys are off while migrating).
-- `sealed` is what Gathr keeps for an account whose engine keeps no login of its own (an Antigravity account on a
-- Gemini API key): JSON such as {"key": "..."}, sealed for this computer's user (`seal.rs`). NULL for the rest.
CREATE TABLE accounts_next (
    id TEXT PRIMARY KEY,
    engine TEXT NOT NULL,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,
    created_ts INTEGER NOT NULL,
    kind TEXT,
    sealed BLOB
) STRICT;
INSERT INTO accounts_next (rowid, id, engine, name, name_key, created_ts, kind)
    SELECT rowid, id, engine, name, name_key, created_ts, kind FROM accounts;
DROP TABLE accounts;
ALTER TABLE accounts_next RENAME TO accounts;
CREATE UNIQUE INDEX accounts_by_name ON accounts (name_key);
