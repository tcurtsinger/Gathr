-- Which apps of a tool the person switched off, by name, separated by spaces. An app's actions are named
-- `<app>-<action>`; an app switched off is not handed to engines. Every tool from before has every app on.
ALTER TABLE tools ADD COLUMN apps_off TEXT NOT NULL DEFAULT '';
