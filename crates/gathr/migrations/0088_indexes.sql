-- Indexes only. Adding or dropping one never rebuilds a table, so every rowid stays, and with it the search index
-- that points at `messages` by rowid (0015).

-- A chat's delete removes its engine frames by chat, which was a scan of every frame.
CREATE INDEX engine_raw_by_chat ON engine_raw (chat_id);

-- A turn's messages of every role and kind: its last words, what it answers and its thumbs-up are read by turn at
-- each turn's end. It serves the reads of a turn's opening too, so the index of openings alone goes.
CREATE INDEX messages_by_turn ON messages (turn_id, ts);
DROP INDEX messages_opening;

-- Nothing writes an event's room.
DROP INDEX events_by_room;
