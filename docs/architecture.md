# Service boundaries

```text
Ramp agent CLI -> local scanner -> human review -> /v1/imports
                 |-> optional source-only check -> /v1/imports/check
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
  of the same role is allowed. Serialized units cannot be counted
  more than once in a record. Retiring hides a record, never erases history.
- **[Catalog](catalog.md)** revisions cite product evidence, normalized
  measurements, directional interfaces and immutable files by SHA-256. They
  have their own sequence. Nothing in a sheet verifies the physical tool,
  writes a machine or changes the inventory cursor.
- **[Fusion](../fusion/)** snapshots are immutable by hub, file and saved
  version. The head and current component index advance in the same transaction.
  A source path or label change cannot replace CAM data. Decisions are versioned
  independently and resolved against active products and current catalog evidence
  on read. A shared component key never depends on a tool slot or receipt name.
  A kit-only holder match references parent products once each, never bins.
  It cannot stand in for a product, override a decision or hide a conflict.
  Fusion imports and decisions do not change inventory, the feed or Haas Stats.
- **Event** is an append-only post-change snapshot with a global sequence, time,
  actor and optional note. Undo is another event and checks for slot conflicts.
  Receipts and product changes are not silently reversed by stock undo.
- **Intake** stages the same transaction used by apply and rolls it back.
  Each distinct, reviewed quantity adds available stock once. Missing
  quantities leave the bin in need of a count. The preview digest binds
  this behavior; the source ledger and committed retries survive upgrades.
  Only reviewed item fields and hashed references enter Shop.

A single service owns a WAL database on local persistent storage. The writer
takes a SQLite immediate transaction before checking keys, revisions and
availability. The event, current view, import keys and replay response commit
together. A retry uses the same actor and key. A different request under the
same key yields 409. Keep one writer replica. Stop it before copying the
complete private data directory or take one consistent volume snapshot.
The database, WAL and sibling `<database>.assets/` directory belong together.
Protect backups and test restoring them together; SQLite alone omits the bytes.

## One machine registry

Haas Stats owns enrollment, names, availability and observations. Shop serves a
read-only, in-memory projection at `GET /v1/machines`. It filters out addresses,
serials, details, offsets, alarms and events. A direct collector is polled every
10 seconds. Otherwise the HA companion relays only the needed fields from the
single loaded Haas Stats integration to a private bridge-only route. This path
is not in the HA proxy or the public schema and is disabled with a direct source.
Both the directory refresh and each controller's `last_seen` must be at most
75 seconds old for a live table. Polling a cached report does not renew it.
An old, missing, invalid or future observation leaves that machine enrolled
but offline, without expiring other machines. No controller credentials are
needed in Shop for the native HA route.

`GET /v1/machines/{id}/tools` returns reported slots, paired stock and
`needs_review`. Tool numbers are canonical (`04`, `t04` and `T4` are `T4`).
A pocket move, including into the spindle, is not a tool change. A disappeared
number in a complete table, or a changed known type, prompts review. A null
table indicates no reliable information, not an empty magazine. If the table
is unavailable, a person can confirm a placement on an enrolled machine.
Removing or reporting a broken piece works even after unenrollment. Reinstating
it requires a current enrollment. Observations never move stock. The inventory
cursor does not advance when a controller changes state.

A machine-only observation is a real piece, not a fake pocket. The unslotted
table holds at most one pending position per (machine, inventory record). A
later assignment deletes it and claims a numbered position in one transaction.
The snapshot, machine projection, change feed and counts include observations.
Breaking or removing a pending piece targets its machine with no slot, never a
wildcard. Installing an available piece debits one spare with or without a
slot. Observing an extra piece or assigning its position later does not.
An identical replacement moves one spare to broken in the totals while the
mount remains unchanged. Only the selected bin changes; undo restores both
counts in a single event. Serial cardinality includes known and pending
locations. A selected live tool may carry a type precondition checked against
the current table, not the inventory revision. Cutter types do not belong to
holders; disappearing numbers still require review for both.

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

The HA break action may look up an omitted revision. The service still checks
that ETag before the first write. The bridge marks the lookup so that a retry
of the same action in the same HA context can replay its original result even
if a later read sees a new revision. A caller-supplied revision remains part
of the request identity. The public proxy never forwards the lookup marker.

The optional same-pod mode is explicit YAML opt-in. The service and companion
share an ephemeral bridge credential file in a private memory mount, not a
hard-coded loopback bypass. Only the service owns the inventory volume.
