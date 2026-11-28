CREATE TABLE projects (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL UNIQUE,
  created_at  TEXT NOT NULL
);

CREATE TABLE repos (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  path        TEXT NOT NULL UNIQUE,          -- canonical main repo root
  label       TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  UNIQUE (project_id, label)
);

CREATE TABLE dirs (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  path        TEXT NOT NULL UNIQUE,
  created_at  TEXT NOT NULL
);

CREATE TABLE plans (
  project_id       INTEGER NOT NULL REFERENCES projects(id),
  id               TEXT NOT NULL,            -- PLAN-1
  title            TEXT NOT NULL,
  status           TEXT NOT NULL,            -- draft|active (awaiting_approval and complete are derived)
  checks           TEXT NOT NULL DEFAULT '[]',    -- JSON array: the plan's own checks (resolved at import)
  item_checks      TEXT NOT NULL DEFAULT '[]',    -- JSON array: default checks for its items (resolved at import)
  merge_target     TEXT,                     -- branch for the merged check; NULL = main
  goal             TEXT NOT NULL DEFAULT '',
  constraints      TEXT NOT NULL DEFAULT '',
  non_goals        TEXT NOT NULL DEFAULT '',
  success_criteria TEXT NOT NULL DEFAULT '',
  track            TEXT,
  created_at       TEXT NOT NULL,
  updated_at       TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);

CREATE TABLE plan_versions (
  project_id    INTEGER NOT NULL,
  plan_id       TEXT NOT NULL,
  version       INTEGER NOT NULL,              -- assigned by the store, in import order
  base_version  INTEGER,                       -- the file's declared base; NULL when absent
  source_path   TEXT,
  source_sha256 TEXT NOT NULL,
  source_text   TEXT NOT NULL,
  imported_at   TEXT NOT NULL,
  PRIMARY KEY (project_id, plan_id, version),
  FOREIGN KEY (project_id, plan_id) REFERENCES plans(project_id, id)
);

CREATE TABLE items (
  project_id          INTEGER NOT NULL REFERENCES projects(id),
  id                  TEXT NOT NULL,         -- T-12, OP-1
  kind                TEXT NOT NULL,         -- task|operator
  title               TEXT NOT NULL,
  summary             TEXT,                  -- one line, at most 120 characters; NULL = none
  spec                TEXT NOT NULL DEFAULT '',
  criteria            TEXT NOT NULL DEFAULT '',
  state               TEXT NOT NULL,         -- open|in_progress|done|cancelled (accepted is derived)
  triage              TEXT NOT NULL,         -- ready|backlog|shaping (untriaged returns with WP-12)
  checks              TEXT NOT NULL DEFAULT '[]',    -- JSON array of check names (resolved at creation)
  risk                TEXT,                  -- high; NULL = normal
  risk_reason         TEXT,                  -- required when risk is set (validator)
  track               TEXT,
  model_class         TEXT,                  -- lightweight|standard|advanced|frontier; NULL = none
  owner               TEXT,                  -- current claim; cleared by release
  claimed_at          TEXT,                  -- current claim; cleared by release
  source_plan_version INTEGER,               -- set for plan-sourced items; edit refuses them
  created_at          TEXT NOT NULL,
  updated_at          TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);
-- No done_at: when an item was done comes from its latest `done` event.
-- No stored acceptance: check results come from events and are evaluated on read.
-- No review_mode, priority, tags or locally_edited.

CREATE TABLE edges (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  from_id     TEXT NOT NULL,
  to_id       TEXT NOT NULL,
  type        TEXT NOT NULL,                 -- closed vocabulary: depends|plan (bootstrap)
  attrs       TEXT NOT NULL DEFAULT '{}',    -- plan: {"ord":3}; depends: {} (no attributes)
  created_at  TEXT NOT NULL,
  PRIMARY KEY (project_id, from_id, to_id, type)
);
CREATE UNIQUE INDEX edges_one_plan_per_item ON edges(project_id, from_id) WHERE type = 'plan';
CREATE INDEX edges_by_target ON edges(project_id, to_id, type);

CREATE TABLE notes (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL,
  item_id     TEXT NOT NULL,
  kind        TEXT NOT NULL,                 -- handoff|progress|finding|gap|assumption|rejection
  subkind     TEXT,                          -- handoff: done|release
  body        TEXT NOT NULL,
  author      TEXT NOT NULL,
  created_at  TEXT NOT NULL,
  FOREIGN KEY (project_id, item_id) REFERENCES items(project_id, id)
);

CREATE TABLE events (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  subject_id  TEXT,                          -- item or plan ID; NULL for project-level
  kind        TEXT NOT NULL,                 -- created|edited|claimed|released|done|approved|check_waived|verified|triaged|edge_added|imported|...
  actor       TEXT NOT NULL,
  payload     TEXT NOT NULL DEFAULT '{}',
  created_at  TEXT NOT NULL
);
CREATE INDEX events_by_subject ON events(project_id, subject_id, id);

CREATE TABLE id_counters (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  prefix      TEXT NOT NULL,                 -- T|OP|PLAN
  next        INTEGER NOT NULL,
  PRIMARY KEY (project_id, prefix)
);
