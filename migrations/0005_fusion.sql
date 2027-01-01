-- Immutable saved CAM payloads. Only the head pointer and its compact
-- component index move; partial scans never prune other documents.
CREATE TABLE fusion_documents (
    sequence INTEGER PRIMARY KEY,
    document TEXT NOT NULL,
    version INTEGER NOT NULL CHECK(version > 0),
    version_id TEXT NOT NULL,
    actor TEXT NOT NULL,
    imported_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    summary TEXT NOT NULL CHECK(json_valid(summary)),
    body TEXT NOT NULL CHECK(json_valid(body)),
    UNIQUE(document,version),
    UNIQUE(document,version_id)
) STRICT;

CREATE TABLE fusion_heads (
    document TEXT PRIMARY KEY NOT NULL,
    sequence INTEGER NOT NULL UNIQUE REFERENCES fusion_documents(sequence)
) WITHOUT ROWID, STRICT;

CREATE TABLE fusion_uses (
    sequence INTEGER NOT NULL REFERENCES fusion_documents(sequence),
    component TEXT NOT NULL,
    sample TEXT NOT NULL CHECK(json_valid(sample)),
    PRIMARY KEY(sequence, component)
) WITHOUT ROWID, STRICT;
CREATE INDEX fusion_by_component ON fusion_uses(component,sequence);

-- Links are independent of both stock events and catalog publications.
CREATE TABLE fusion_decisions (
    component TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision > 0),
    actor TEXT NOT NULL,
    changed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    choice TEXT NOT NULL CHECK(json_valid(choice)),
    PRIMARY KEY(component,revision)
) WITHOUT ROWID, STRICT;
