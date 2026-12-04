-- Remote control: the chats each paired computer shares, as it last listed them, so they are still listed while it is
-- off. Replaced for a computer when its list changes; gone with the computer.
CREATE TABLE remote_chats (
    computer_id TEXT NOT NULL REFERENCES computers (id) ON DELETE CASCADE,
    chat_id TEXT NOT NULL,
    title TEXT NOT NULL,
    project_name TEXT,
    PRIMARY KEY (computer_id, chat_id)
) STRICT;
