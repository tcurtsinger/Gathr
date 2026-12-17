-- Models that run on this computer: downloaded by Gathr (owned) or imported where they lie.
CREATE TABLE local_models (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('hf', 'file', 'server')),
    repo TEXT,
    revision TEXT,
    -- JSON array of {"path", "size", "role"}: role is main, split, mmproj or draft.
    files TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    -- The GGUF header's scalar keys, as JSON.
    metadata TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('downloading', 'ready', 'missing', 'failed')),
    owned INTEGER NOT NULL,
    created_ts INTEGER NOT NULL
) STRICT;
