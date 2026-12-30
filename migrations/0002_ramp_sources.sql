-- Keep the original Ramp line table intact for clients predating provenance.
-- Aliases point at the original purchase, never at a second inventory event.
CREATE TABLE ramp_sources (
    source_key TEXT PRIMARY KEY NOT NULL REFERENCES ramp_lines(source_key),
    original_key TEXT NOT NULL REFERENCES ramp_lines(source_key),
    receipt_key TEXT NOT NULL,
    line_index INTEGER NOT NULL CHECK (line_index >= 0),
    purchase_key TEXT,
    line_key TEXT NOT NULL,
    scan_key TEXT NOT NULL,
    UNIQUE (receipt_key, line_index)
) STRICT;
CREATE INDEX ramp_receipt_identity ON ramp_sources(receipt_key, line_key);
CREATE INDEX ramp_purchase_identity ON ramp_sources(purchase_key, line_key, original_key, scan_key);
