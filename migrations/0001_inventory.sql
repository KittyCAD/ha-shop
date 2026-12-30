-- A product describes one specification. Multiple bins or individual serialized
-- units can reference it. Inventory IDs and events are never recycled.
CREATE TABLE products (
    id TEXT PRIMARY KEY NOT NULL,
    part_key TEXT UNIQUE,
    spec TEXT NOT NULL CHECK (json_valid(spec))
) STRICT;

CREATE TABLE inventory (
    id TEXT PRIMARY KEY NOT NULL,
    product_id TEXT NOT NULL REFERENCES products(id),
    revision INTEGER NOT NULL CHECK (revision > 0),
    state TEXT NOT NULL CHECK (json_valid(state))
) STRICT;
CREATE INDEX product_stock ON inventory(product_id, id);

-- A broken cutter leaves its holder in the spindle. A tool number alone is
-- neither a product identifier nor a guarantee of a particular physical tool.
CREATE TABLE mounts (
    machine_id TEXT NOT NULL, -- external Haas Stats enrollment, never a local item
    slot TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('holder', 'cutter', 'fixture')),
    item_id TEXT NOT NULL REFERENCES inventory(id),
    paired_type TEXT,
    PRIMARY KEY (machine_id, slot, role)
) WITHOUT ROWID, STRICT;
CREATE INDEX mounted_items ON mounts(item_id, machine_id, slot, paired_type);

CREATE TABLE events (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    item_id TEXT NOT NULL REFERENCES inventory(id),
    occurred_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    actor TEXT NOT NULL,
    action TEXT NOT NULL,
    note TEXT,
    snapshot TEXT NOT NULL CHECK (json_valid(snapshot))
) STRICT;
CREATE INDEX item_events ON events(item_id, sequence DESC);

-- No provider IDs, receipt contents, URLs, card or employee data.
CREATE TABLE ramp_lines (
    source_key TEXT PRIMARY KEY NOT NULL,
    fingerprint TEXT NOT NULL,
    item_id TEXT NOT NULL REFERENCES inventory(id)
) STRICT;

CREATE TABLE operations (
    actor TEXT NOT NULL,
    key TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    response TEXT NOT NULL CHECK (json_valid(response)),
    PRIMARY KEY (actor, key)
) WITHOUT ROWID, STRICT;

CREATE VIEW stock_view AS
SELECT i.id, i.revision, p.spec, i.state,
       (SELECT json_group_array(json_object('machine_id', m.machine_id, 'slot', m.slot, 'paired_type', m.paired_type))
          FROM (SELECT machine_id, slot, paired_type FROM mounts
                WHERE item_id=i.id ORDER BY machine_id, slot) AS m) AS positions
FROM inventory i JOIN products p ON p.id=i.product_id;
