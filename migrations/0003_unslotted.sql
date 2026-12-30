-- An operator can confirm one piece without identifying a tool number yet.
-- No placeholder T number, no role taken in the controller's table.
CREATE TABLE unslotted (
    machine_id TEXT NOT NULL,
    item_id TEXT NOT NULL REFERENCES inventory(id),
    PRIMARY KEY (machine_id, item_id)
) WITHOUT ROWID, STRICT;
CREATE INDEX unslotted_items ON unslotted(item_id, machine_id);

CREATE VIEW inventory_view AS
SELECT s.*, (SELECT json_group_array(machine_id) FROM unslotted WHERE item_id = s.id) AS unslotted
FROM stock_view s;
