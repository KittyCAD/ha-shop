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

## Haas Stats

For a regular Home Assistant install, set up the [Haas Stats integration](https://github.com/KittyCAD/haas-stats).
Shop discovers a single loaded collector automatically. Enroll or rename machines
there. For a same-pod deployment, configure `SHOP_HAAS_URL=http://127.0.0.1:8080`
on Shop. A standalone server can also point to a dedicated HTTPS collector and
use `SHOP_HAAS_TOKEN_FILE`. Only one source is used at a time.

When upgrading to 0.3.1, update the companion and service together. Earlier
companions do not relay the controller timestamp. Missing reports and reports
older than 75 seconds leave the machine listed but hide its live tool table.
Saved placements are still available.

In **Machines**, select the machine and a reported tool number. An empty
slot opens the inventory picker directly. On a partial assembly select **Pair
inventory**. Choose a cutter or a holder. Confirm **Already installed** if
you found it in place, or **Use 1 spare** if taking a piece from stock.
A tool number stays with a tool even as its pocket changes.

You can start from an item, including an uncounted Ramp purchase: select
**Pair to machine**, choose a machine and optionally select a tool number
(or table position for workholding). No live table? Leave the number blank
unless you can read it at the machine. **Already installed** records a
confirmed placement without inventing a slot. One piece per bin per machine
can await a position at a time. Select **Add position** when known.

If Haas later reports a type for an untyped cutter, or the type changes,
the slot shows **Check pairing**. Inspect the physical tool. If it's still
the same piece, select **Check cutter** and **Confirm cutter**. Only the
reported type changes; the piece, holder and spare counts stay in place.

**Undo last change** corrects a mistaken pairing without adding a spare.
**Remove** physically returns a usable piece to the bin. Live reports never
alter counts or write to the controller.

## Report a broken piece

Open a record, select **Report broken**, then choose the spare or machine
position and confirm. From a signed-in dashboard, call the HA action:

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
