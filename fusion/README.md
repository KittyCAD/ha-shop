# Shop Sync for Autodesk Fusion

**Scan setups for Shop** reads saved CAM data from the active Fusion hub.
**Sync Shop tools** goes the other way, into a dedicated local tool library.
These commands are independent. Neither runs automatically. You do not need a
library, bindings or a CLI to bring existing setups into Shop.

## Bring saved setups into Shop

1. Install Shop and its Home Assistant companion at 0.6.0 or later. Extract
   [ShopSync.zip](https://github.com/KittyCAD/ha-shop/releases/latest/download/ShopSync.zip).
   In Fusion Desktop, open **Design → Utilities → Scripts and Add-Ins**.
   Add the extracted `ShopSync` directory and run the add-in.
2. Check the selected hub, then choose **Scan setups for Shop** in the Design
   workspace's add-ins panel. Confirm the hub. Save the private `.jsonl` file
   outside your checkout. No credentials are needed for file export.
3. In Home Assistant, open **Shop → Setups → Import scan**. Choose the file,
   check the counts and tap **Import scan**. If Fusion has a configured
   [Shop CLI](../README.md#cli) with an HTTPS Home Assistant URL and operator
   access, the scan also offers to send directly to that host instead.
4. Search by design, setup, machine or part. Pick a setup, expand an operation
   and use **Match holder** or **Match cutter**. Or open **Review matches**
   to work through unique components, most-used first. Check **Where it’s
   used**, choose a product and **Save match** once. Leave it unmatched if
   uncertain. **Use automatic match** removes a previous override.

The add-in reads the latest complete saved versions that the signed-in account
can access. Unsaved, changed and unavailable designs are skipped and reported.
Only documents opened invisibly by the scan are eligible for closing. Cancel
before export finishes to keep the last file. Unchanged versions are reused
after rediscovery in the same account and hub. Delete the private `ha-shop`
cache in `~/Library/Caches` (Mac) or `%LOCALAPPDATA%` (Windows) for a cold
read. Scans, caches and Shop backups contain private job information. Import
only material that can be shared with **all Shop readers**.

A scan is a snapshot, not a live tool table. Re-scan after saving changes in
Fusion. Retrying a file does not duplicate versions or stock. A partial scan
never deletes other designs. If a newer saved version removes all CAM, a scan
with the prior version in its cache publishes the empty setup list.

## What gets matched

- The reader uses [all operations](https://help.autodesk.com/cloudhelp/ENU/Fusion-360-API/files/cam_Setup_allOperations.htm)
  in each setup, including nested operations. It preserves order, setup context,
  the tool and holder actually assigned to each operation, offsets, preset,
  feed and spindle speed when available, and the saved NC program order.
- [Toolpath status](https://help.autodesk.com/cloudhelp/ENU/Fusion-360-API/files/cam_Operation.htm)
  distinguishes generated, invalid, absent, suppressed and in-progress paths.
  This is not a stream of XYZ moves or a posted program. The scan never edits
  designs, tools or libraries and never regenerates or posts code.
- Unique manufacturer and part matches, including documented single-part
  Fusion catalog data, must agree with known types and dimensions. A T number,
  name, diameter or supplier cross-reference alone is not a match.
- **Kit match** identifies a holder model, not a spare. If there is no
  stand-alone match or conflict, Shop checks manufacturer, part number and
  gauge length against [documented kit contents](../docs/catalog.md#kit-holders).
  Open **View kit** or **View kits** to find the parent sets. Check the
  physical kit before use. A missing holder stays missing.
- Confirmations are scoped to a hub and a specific cutter or holder identity,
  including its geometry. A changed product goes back to review. Matching
  neither reserves inventory nor pairs anything to a machine. Check the actual
  assembly and the source CAM before use.

## CLI and API

Use the same work Home Assistant credentials as the rest of the CLI. Keep
tokens in the credential manager, not in scans, scripts or prompts.

```sh
export SHOP_TRANSPORT=home-assistant
ha-shop fusion import --input /path/to/shop-setups.jsonl
ha-shop fusion list
ha-shop fusion show "$design_id" --json
ha-shop fusion review --json
# After checking the proposed product and where the component is used:
ha-shop fusion match "$component_id" "$product_id" --revision "$revision"
ha-shop fusion review --all
ha-shop fusion review --all --json | jq '.[] | select(.state == "kit") | {holder: .component.part_number, kits: [.kit_references[].part_number]}'
```

In Shop 0.7 and later, `state: "kit"` has `product: null`. It is omitted from
the default review queue. Each result is one Fusion definition, **not** a
quantity. Never add up kit references, setups or uses to infer stock.
For other states, kit references are hints only. Adding a stand-alone product,
changing a kit sheet or retiring a kit updates matching without another scan.
The optional library sync below never selects a kit as a holder.

For Codex or another read-only integration: “Use `ha-shop fusion list --json`
and `ha-shop fusion show ID --json`. Group unresolved components by vendor
and ordering code, include affected setups, and list invalid or missing paths.
Do not import, confirm, post or change stock.” Use a Shop reader account.
The CLI also supports `unmatch`, `reset`, and `show ID --version N`.

The [API](../openapi/api.json) accepts one document per POST, not a file
upload. Each nonblank scan line is a document (max 1 MiB). The UI accepts
files up to 32 MiB; the CLI streams larger scans or stdin. A partially applied
scan is safe to retry. Use the Home Assistant prefix `/api/ha_shop/v1` in
place of `/v1` when going through the companion.

| Endpoint | Result |
| --- | --- |
| `GET /v1/fusion/documents` | Latest summaries and one match per component ID |
| `POST /v1/fusion/documents` | Record one immutable saved design version |
| `GET /v1/fusion/documents/{id}?version=N` | Operations and current matches, latest if version omitted |
| `PUT /v1/fusion/components/{id}/match` | Link an exact Shop product identity, unmatch or reset |

Writes require operator access and an `Idempotency-Key`. For decisions send
`If-Match` with the quoted component revision (initially `"0"`) and
`{"action":"link","product":…}` using a current product identity, or
`{"action":"unmatch"}` / `{"action":"reset"}`. A conflicting version or
product returns 409; a concurrent decision returns 412. Refresh before retrying.

## Optional: sync confirmed inventory to a local Fusion library

**Sync Shop tools** reads Shop and only writes a local library. It does not
replace tools already copied into a CAM document.

1. Install the [Shop CLI](../README.md) and confirm
   `ha-shop --transport home-assistant --json list` works. Start Fusion with the
   same `HOME_ASSISTANT_URL` and securely injected `HOME_ASSISTANT_TOKEN_FILE` or
   `HOME_ASSISTANT_TOKEN`. A user with read-only inventory permission is enough.
   Keep credentials out of the add-in, bindings and project files.
2. Make a private `~/.config/ha-shop/fusion/` folder outside this checkout.
   For each approved definition, use Fusion to export a **single-tool JSON
   library** there, for example `stub-drill.json`. Preserve the approved holder,
   tool number, geometry, presets, feeds and speeds. Shop never derives them from
   a receipt, controller metadata or the sidebar drawing.
3. Create `bindings.json` in that private folder. Use Shop **product** IDs,
   not bin IDs. Each `export` is a local file stem, not a path. Use one mode:

   **Loose stock** includes one copy per verified cutter product with at least
   one counted spare. Broken, mounted-only, retired, pending and unverified
   pieces don't qualify. Fixtures and workholding aren't cutting tools.

   ```json
   {"tools":[{"product":"drill-6","export":"stub-drill"}]}
   ```

   **Machine** requires a current, complete table, no flagged mismatches,
   and both a confirmed verified cutter and holder at the exact tool number.
   A pending bin count does not invalidate a physically confirmed pair.
   A machine-only observation is never a Fusion tool number.
   Check `ha-shop --transport home-assistant --json tools mill-1` first.
   The approved export must use the same tool number. A pocket move doesn't
   change the pairing. This mode stops rather than treating an outage as empty.
   Confirm the exported holder and cutter in Fusion. Pin the exact approved
   bytes using the `sha256` printed by `ha-shop catalog inspect stub-drill-in-er32.json`.
   Existing machine-mode bindings need this field on upgrade. It is optional
   for loose stock.

   ```json
   {
     "machine":"mill-1",
     "tools":[{"product":"drill-6","holder":"chuck-32","slot":"T4","export":"stub-drill-in-er32","sha256":"<reviewed file digest>"}]
   }
   ```

4. Invoke **Sync Shop tools** in the Design workspace's add-ins panel.
   Review the local library and physical setup before using any tools.

The first sync imports a new local library, even when a similarly named one
exists. Later syncs check the saved asset URL and content before replacing only
that copy. Removing or breaking a cutter removes it from that managed selection
on the next successful sync unless another eligible spare still qualifies.
Moving the library or editing it in Fusion stops the sync. Keep your edits in
a separate library, back up the matching local `managed-*.json` receipt and
move that receipt aside to request a fresh library. Don't share these files.

Uses Autodesk's [ToolLibrary](https://help.autodesk.com/cloudhelp/ENU/Fusion-360-API/files/cam_ToolLibrary.htm)
and [ToolLibraries](https://help.autodesk.com/cloudhelp/ENU/Fusion-360-API/files/cam_ToolLibraries.htm)
interfaces. Fusion supplies the `adsk` runtime. The add-in is not bundled with
the Home Assistant companion and has no pip dependencies.
