-- A message sent into a turn under way that its engine hasn't said it read (`unread`): what opens its own turn if it is
-- never read (`Opened`, as `turns.opened_by` names it), none once read or moved to a turn. A crash leaves it set, and
-- the next start queues it as that turn. A column only: no row is rewritten.
ALTER TABLE messages ADD COLUMN unread TEXT;
CREATE INDEX messages_unread ON messages (ts) WHERE unread IS NOT NULL;
