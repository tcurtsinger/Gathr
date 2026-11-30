-- When a turn was sent to its engine, its opening read at that moment: the agent's next turn in the chat hears
-- what came after it. A turn stopped while it waited has none, so it hides nothing. Turns from before count as
-- sent when made, as they did.
ALTER TABLE turns ADD COLUMN sent_ts INTEGER;
UPDATE turns SET sent_ts = created_ts WHERE position IS NOT NULL;
