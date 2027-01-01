# Install Shop

Use a matching release of the Rust service and Home Assistant companion.
The companion supplies the **Shop** sidebar. The service stores inventory.
The Ramp CLI runs separately on an operator's computer, never inside HA.

## Home Assistant with Supervisor

1. Add `https://github.com/KittyCAD/ha-shop` to the app store, install **Shop**
   and start it. Leave its network port unpublished. Supervisor assembles the
   image from the matching public Linux archive and checks its SHA-256 file.
   You don't need a registry credential or a Rust compiler.
2. Extract the matching [release](https://github.com/KittyCAD/ha-shop/releases)'s
   `ha_shop.zip` under `config/custom_components/ha_shop/`, or add this repository
   as a custom integration in your community store. Restart Core.
3. In **Settings → Devices & services**, confirm the discovered Shop service.
   If it has not appeared, choose **Add integration → Shop → Connect the Home
   Assistant app**. The app exchanges its pairing credential through Supervisor.
4. Open **Shop**. Grant inventory read and control permissions only to the
   people who should have those capabilities. The **Inventory records**
   sensor is the permission anchor. Its entity ID may be renamed.

Use protected cold backups of the app's private data. Do not put credentials
in your dashboard, Lovelace YAML, frontend URLs or app options.

## Standalone

The release archive for your platform includes `shop-server` and `ha-shop`.
Run the service as an unprivileged user with a private data directory.
The listener defaults to `127.0.0.1:8080`. Pass separate credentials via files
injected from your secret manager. Generate independent, high-entropy tokens
(at least 32 visible ASCII characters each).

```sh
umask 077
shop-server --database /var/lib/shop/inventory.sqlite3 \
  --bridge-token-file /run/secrets/shop-bridge \
  --token-file /run/secrets/shop-operator \
  --read-token-file /run/secrets/shop-reader
```

Only configure the roles you need. A bridge token is exclusively for HA.
For the standalone UI, open the service origin and use an operator or reader
credential. It is kept in page memory only. Use an authenticated TLS proxy
for non-loopback access. Protect the service origin and never share it over
unencrypted public networks.

Install the companion ZIP as above, then choose **Connect a standalone service**.
Supply the origin as reachable from Core and the bridge credential.
For an isolated, same-pod deployment, bind the sidecar to `127.0.0.1:8081`,
mount the same private ephemeral file at `/run/ha-shop/bridge` for both
processes and pass the file via `SHOP_BRIDGE_TOKEN_FILE`. Add this opt-in to
Core's configuration instead of linking manually:

```yaml
ha_shop:
  sidecar: true
```

This creates one native config entry on startup. It never overwrites an
existing entry. No pairing material is copied into the YAML or the entry.
A fresh credential may be generated in memory for each pod. The database must
be persistent; the bridge file should not be.

## Specifications and backups

Keep the service, CLI and companion on the same release. Before migrating,
stop the writer and back up its entire private data directory. For example,
`inventory.sqlite3` and `inventory.sqlite3.assets/` must travel together,
including SQLite side files. To roll back, restore the matching data snapshot
and release together. A SQLite-only copy loses manuals and models.

The catalog shares this volume. The default file budget is 2 GiB, adjustable
with `SHOP_ASSET_BUDGET` (bytes) on a standalone service. Leave room for
SQLite, temporary writes, snapshots and any other apps. Keep the directory
off web roots. No object store, bucket credentials or public file URL is used.
See the [catalog guide](https://github.com/KittyCAD/ha-shop/blob/main/docs/catalog.md)
for imports, transfers, retention and recovery.

## Haas Stats

For a regular Home Assistant install, set up the [Haas Stats integration](https://github.com/KittyCAD/haas-stats).
Shop discovers a single loaded collector automatically. Enroll or rename machines
there. For a same-pod deployment, configure `SHOP_HAAS_URL=http://127.0.0.1:8080`
on Shop. A standalone server can also point to a dedicated HTTPS collector and
use `SHOP_HAAS_TOKEN_FILE`. Only one source is used at a time.

Update the service and companion together and reload the panel. Missing
reports and reports older than 75 seconds leave the machine listed but
hide its live tool table. Saved placements are still available.

Reviewed Ramp quantities now go straight into stock. Choose **Adjust count**
to correct the number of usable spares. Missing quantities and unresolved
receipts from older versions still use **Confirm count**. Filter inventory by
machine, stock status, category, manufacturer or location.

In **Machines**, choose a machine. Search for a tool number, pocket or part,
or filter for an incomplete assembly. T4 and pocket 4 are different: the tool
number stays with a tool even when it changes pockets. Choose the tool number,
then **Pair inventory** if another part is already paired.

You can also start from the item: **Pair to machine**, then select the machine.
Leave the position blank if you don't know the number. Choose **Use 1 spare**
for a piece included in the count. For an extra piece, choose **Pair extra**
or **Already installed** when no spares are available. One piece per bin per
machine can await a position. **Add position** won't deduct another spare.

If Haas later reports a type for an untyped cutter, or the type changes,
the slot shows **Check pairing**. Inspect the physical tool. If it's still
the same piece, select **Check cutter** and **Confirm cutter**. Only the
reported type changes; the piece, holder and spare counts stay in place.

**Undo last change** corrects a mistaken pairing without adding a spare.
**Return to stock** puts a usable piece back in its bin. Live reports never
alter counts or write to the controller.

## Report a broken piece

Open the slot, select **Report broken**, then **Mark broken**. The holder
stays paired. If you've already installed an identical spare, check
**Replaced with an identical spare**, then **Log swap**. From Inventory, select
which piece only if asked. **Undo break** corrects a mistake; **Request
reorder** flags the item without placing an order.

From a signed-in dashboard, call the HA action:

```yaml
action: ha_shop.report_broken
data:
  item_id: bit-6
  machine_id: mill-1
  slot: T04
  note: Chipped cutting edge
```

If the tool is on a machine without a known position, supply the machine
and `unslotted: true` instead of a slot. Omit both placement fields for a
spare. The action checks the authenticated
HA user's control permission, not a name supplied in the request. No action
writes to a machine or places a purchase order.

For bulk receipts, use [reviewed Ramp intake](../docs/ramp.md). For other
sources, use manual entry or the [API](../openapi/api.json).

## Saved Fusion setups

Install the [Fusion Desktop add-in](../fusion/) and run **Scan setups for Shop**
in the intended hub. An operator can choose **Shop → Setups → Import scan**
or use `ha-shop --transport home-assistant fusion import --input FILE`.
Imports are visible to Shop readers. Keep scan files private. **Review matches**
lists each cutter and holder once across designs. A match is not a machine
pairing, stock reservation or approval to run a toolpath.

**Kit match** means the holder model is listed in a kit, not that a spare
is available. Expand the operation and choose **View kit** or **View kits**
for its inventory location. **Review matches → Kit matches** shows these
holders separately. Choose **Change match** to correct one across setups.
