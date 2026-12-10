-- T-54: plans activate on import; drop the redundant stored status column
-- (awaiting approval and complete remain derived on read).
ALTER TABLE plans DROP COLUMN status;
