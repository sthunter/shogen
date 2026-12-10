-- T-56: optional single-valued, free-text classification for standalone items.
ALTER TABLE items ADD COLUMN item_type TEXT;
