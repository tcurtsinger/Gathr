-- Why a question was closed unanswered, when its agent or the person closed it: `taken_back` (its agent took it
-- back), `asked_again` (its agent asked a new one in its place) or `dismissed` (the person). NULL for the rest,
-- closed when their chat was archived or their agent deleted.
ALTER TABLE questions ADD COLUMN closed_why TEXT;
