-- A chat's time limit, set by the person (`timer`): the minutes it was set for, and when it is up. Once up, the
-- time is cleared and the minutes stay until Gathr's pause line is written, after the wrap-up turns end.
ALTER TABLE chats ADD COLUMN timer_minutes INTEGER;
ALTER TABLE chats ADD COLUMN timer_until_ts INTEGER;
