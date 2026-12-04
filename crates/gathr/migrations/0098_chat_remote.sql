-- Remote control's switch on a chat (`remote`): on, the chat is listed on the person's paired computers. Off by default.
ALTER TABLE chats ADD COLUMN remote INTEGER NOT NULL DEFAULT 0;
