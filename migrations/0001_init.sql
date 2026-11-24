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
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  id          TEXT NOT NULL,                 -- PLAN-1
  title       TEXT NOT NULL,
  status      TEXT NOT NULL,                 -- draft|active|completed|superseded|abandoned
  goal        TEXT NOT NULL DEFAULT '',
  constraints TEXT NOT NULL DEFAULT '',
  non_goals   TEXT NOT NULL DEFAULT '',
  track       TEXT,
  tags        TEXT NOT NULL DEFAULT '[]',    -- JSON array
  created_at  TEXT NOT NULL,
  updated_at  TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);

CREATE TABLE plan_versions (
  project_id    INTEGER NOT NULL,
  plan_id       TEXT NOT NULL,
  version       INTEGER NOT NULL,
  source_path   TEXT,
  source_sha256 TEXT NOT NULL,
  source_text   TEXT NOT NULL,
  imported_at   TEXT NOT NULL,
  PRIMARY KEY (project_id, plan_id, version),
  FOREIGN KEY (project_id, plan_id) REFERENCES plans(project_id, id)
);

CREATE TABLE items (
  project_id          INTEGER NOT NULL REFERENCES projects(id),
  id                  TEXT NOT NULL,         -- WP-12, T-3
  kind                TEXT NOT NULL,         -- work_package|todo
  title               TEXT NOT NULL,
  spec                TEXT NOT NULL DEFAULT '',
  criteria            TEXT NOT NULL DEFAULT '',
  state               TEXT NOT NULL,         -- open|in_progress|done|accepted|cancelled|superseded
  triage              TEXT NOT NULL,         -- untriaged|ready|backlog|shaping
  review_mode         TEXT NOT NULL,         -- none|agent|agent+operator
  acceptance_mode     TEXT NOT NULL,         -- operator|none
  track               TEXT,
  tags                TEXT NOT NULL DEFAULT '[]',
  priority            INTEGER NOT NULL DEFAULT 0,
  model_class         TEXT,                  -- lightweight|standard|advanced|frontier; NULL = none
  owner               TEXT,
  claimed_at          TEXT,
  done_at             TEXT,
  source_plan_version INTEGER,
  locally_edited      INTEGER NOT NULL DEFAULT 0,
  created_at          TEXT NOT NULL,
  updated_at          TEXT NOT NULL,
  PRIMARY KEY (project_id, id)
);

CREATE TABLE edges (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  from_id     TEXT NOT NULL,
  to_id       TEXT NOT NULL,
  type        TEXT NOT NULL,                 -- closed vocabulary: depends|plan (bootstrap)
  attrs       TEXT NOT NULL DEFAULT '{}',    -- {"until":"done"}, {"ord":3}
  created_at  TEXT NOT NULL,
  PRIMARY KEY (project_id, from_id, to_id, type)
);
CREATE UNIQUE INDEX edges_one_plan_per_item ON edges(project_id, from_id) WHERE type = 'plan';
CREATE INDEX edges_by_target ON edges(project_id, to_id, type);

CREATE TABLE notes (
  id          INTEGER PRIMARY KEY,
  project_id  INTEGER NOT NULL,
  item_id     TEXT NOT NULL,
  kind        TEXT NOT NULL,                 -- handoff|progress|finding|gap|rejection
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
  kind        TEXT NOT NULL,                 -- created|edited|claimed|released|done|triaged|edge_added|imported|...
  actor       TEXT NOT NULL,
  payload     TEXT NOT NULL DEFAULT '{}',
  created_at  TEXT NOT NULL
);
CREATE INDEX events_by_subject ON events(project_id, subject_id, id);

CREATE TABLE id_counters (
  project_id  INTEGER NOT NULL REFERENCES projects(id),
  prefix      TEXT NOT NULL,                 -- WP|T|PLAN
  next        INTEGER NOT NULL,
  PRIMARY KEY (project_id, prefix)
);
