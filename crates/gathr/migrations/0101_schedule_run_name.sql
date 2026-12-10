-- The name a schedule had when it ran, kept with the run: a once is removed as it runs, and the chat's line for that
-- run still says its name. A run from before has none.
ALTER TABLE schedule_runs ADD COLUMN name TEXT;
