-- Independent append-only specification history. Catalog updates never
-- advance a physical count, placement, verification flag or stock cursor.
CREATE TABLE catalog_revisions (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    product_id TEXT NOT NULL REFERENCES products(id),
    revision INTEGER NOT NULL CHECK (revision > 0),
    published_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    actor TEXT NOT NULL,
    sheet TEXT NOT NULL CHECK(json_valid(sheet)),
    UNIQUE(product_id, revision)
) STRICT;

-- Uploaded bytes aren't readable through the API until a committed revision
-- names them. Historical revisions and their files remain reproducible.
CREATE TABLE catalog_blobs (
    sha256 TEXT PRIMARY KEY NOT NULL CHECK(length(sha256) = 64),
    bytes INTEGER NOT NULL CHECK(bytes > 0),
    format TEXT NOT NULL
) WITHOUT ROWID, STRICT;
