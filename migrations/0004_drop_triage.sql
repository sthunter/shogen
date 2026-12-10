-- T-55: plans drive wave-first ready/next and standalone items form the backlog;
-- drop the redundant stored triage column.
ALTER TABLE items DROP COLUMN triage;
