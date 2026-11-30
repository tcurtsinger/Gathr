-- Where the person left off (0057) went with the old chat: nothing reads or writes its marks. No other table points at
-- it and dropping it rebuilds none, so every rowid and the search index stay as they are.
DROP TABLE reads;
