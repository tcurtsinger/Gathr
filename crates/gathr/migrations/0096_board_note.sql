-- A board line's note: where its work stands, as exact as a teammate needs. The line's text is its plain name;
-- the person sees the note when they open the line. NULL when the line has none.
ALTER TABLE board_lines ADD COLUMN note TEXT;
