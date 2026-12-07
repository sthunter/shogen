-- T-25: an item's declared verify commands, as written in the plan (a JSON
-- array of strings). Each is split into an argv list when it runs.
ALTER TABLE items ADD COLUMN verify TEXT NOT NULL DEFAULT '[]';
