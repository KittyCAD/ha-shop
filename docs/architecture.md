# Service boundaries

```text
Ramp agent CLI -> local scanner -> human review -> /v1/imports
                                                   |
Shop CLI / native UI --------> authenticated Rust service -> SQLite
                                      ^
Home Assistant panel / action -> HA companion         read-only consumers
                                 (HA permissions)       use snapshot + feed
```

## Ownership

- **Product** is a reusable, typed specification. Dimensions are millimeters;
  angles are degrees. An absent measurement is unknown, never zero. Exact
  manufacturer and part pairs are unique. A revision to a shared definition
  invalidates all its bins and emits a change for each.
- **Item** is a bin or a serialized unit. Counts track available, broken and
  pending pieces separately. A mount identifies the exact machine and position.
  A cutter, its holder and a fixture are distinct roles. No duplicate occupier
  of the same role is allowed. Machines and serialized units cannot be counted
  more than once in a record. Retiring hides a record, never erases history.
- **Event** is an append-only post-change snapshot with a global sequence, time,
  actor and optional note. Undo is another event and checks for slot conflicts.
  Receipts and product changes are not silently reversed by stock undo.
- **Intake** stages the same transaction used by apply and rolls it back.
  Received quantities are not on-hand stock. Only reviewed product attributes
  and hashed references go into the database.

A single service owns a WAL database on local persistent storage. The writer
takes a SQLite immediate transaction before checking keys, revisions and
availability. The event, current view, import keys and replay response commit
together. A retry uses the same actor and key. A different request under the
same key yields 409. Keep one writer replica and use a consistent SQLite backup
or stop it before copying the volume. Protect the database, WAL and backups.

## Consumers

Use a separate read-only service credential for unattended clients. First
read a complete snapshot with `include_retired=true`; store its cursor
atomically with your view. Apply the event feed in order by stable item ID.
Discard snapshots with an earlier or equal revision. A retired record is a
tombstone. Never use a tool number as a catalog ID.

A CAM exporter may select only reviewed definitions and known placements.
A receipt, the presence of a product in a vendor catalog, or machine telemetry
alone is not proof of possession or cutting geometry. Keep managed libraries
separate from user-owned ones. Workholding belongs in the fixture/setup
workflow, not in a list of cutting tools. Shop never modifies a machine program.

## HA transport

The companion validates an explicit fixed-origin bridge and does not follow
redirects. The published static assets contain no state. Inventory requires
an active HA user with read permission on the inventory records sensor. Changes
also require control permission. Administrators can manage the integration.
HA hashes the calling user ID to produce the audit actor. The backend trusts
that header only from the bridge, never a native client. HA recorder receives
only seven counts. Provider credentials stay with the scanner.

The optional same-pod mode is explicit YAML opt-in. The service and companion
share an ephemeral bridge credential file in a private memory mount, not a
hard-coded loopback bypass. Only the service owns the inventory volume.
