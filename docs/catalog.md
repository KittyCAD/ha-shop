# Product catalog

**Inventory → Filters → Find a fit** takes a stock width or drill diameter in
millimeters. Choose **Results** or press Enter to put away the keyboard
and keep the active filter. Open an item and expand **Specifications & files**.
Look under **More files** for additional models and manuals. **Matching
equipment** follows a mating interface or a manufacturer-supported machine
model. **Installed on** instead shows real placements. **Save** verifies the
local file before downloading it. Use HTTPS or localhost for browser downloads.

## DFM and CAM

Use a reader credential for queries. Pick the [native or Home Assistant
transport](../README.md#cli) explicitly. Product IDs come from `items[].product.id`
in `ha-shop list --json`. Several bins can share one product.

```sh
ha-shop catalog fit --stock-mm 38
ha-shop catalog fit --drill-mm 6 --depth-mm 12 --json
ha-shop catalog get "$product_id"
ha-shop catalog fit --with-product "$product_id" --json
ha-shop catalog fit --machine-id "$machine_id" --json
ha-shop catalog download "$sha256" --output "$new_file"
```

- Stock screening requires both published opening limits, inclusive. A vise
  body with no jaws or unknown travel is not a match. A rating such as
  `force_at_max_torque_n` applies only at the cited `max_torque_nm`. Do not
  scale it to estimate force at another torque or predict a safe cutting load.
- Drills match the exact nominal diameter in mm, not a nearby spot drill.
  Optional depth requires a published maximum, never an inferred flute length.
- Interfaces must match in system and size, with opposite `presents` and
  `accepts` sides. For example, a vise presents a zero-point pattern, a plate
  accepts it, and their stud seats are separate. Match a cutter shank to
  the right collet, not directly to a chuck that takes that collet.
  `matched_interfaces` explains each candidate. `target_revision` is the
  catalog revision used on the selected side. Manufacturer-supported models
  match a current Haas Stats enrollment, not a free-form machine list.
- `available` counts known spares in active bins. `needs_count` signals
  incomplete counts. `unchecked` counts missing evidence among relevant
  products. Zero matches does not prove incompatibility.
- A match is a shortlist, not a setup approval. Check actual jaws, stock,
  orientation, extension, machine options, tolerances, condition, clearance
  and loading. A vendor CAM definition is an input for review, not a verified
  Fusion binding. Shop never runs a downloaded file or writes to a controller.
  [ShopSync](../fusion/) still requires reviewed mappings and verified geometry.

Example for a read-only coding agent: “Use `ha-shop --json catalog fit
--stock-mm 38`. Compare only candidates with known available stock. Fetch
each cited sheet, check revisions, and list its opening, jaw width, force
rating with torque, and source. Say unknown for missing values. Don't publish,
change inventory, install tools or run downloaded files.”

## Attach evidence

Operators can publish a **complete replacement** of a sheet. The stock
revision and counts are not involved. Keep manifests and files private,
outside checkouts. Use licensed sources, not purchase documents, personal
data, credentials or expiring download URLs. The service never visits a URL.

```sh
ha-shop catalog init "$product_id" > sheet.json  # revision printed to stderr
ha-shop catalog inspect model.step              # local SHA-256, size and format
```

Keep the exact `product` identity emitted by `init`. Add sources and data;
indexes into `sources` are zero-based. Below is an illustrative sheet without
files for a fictional product. Use the manufacturer's actual values and date.

```json
{
  "product": {"id":"v1","name":"Sample vise","kind":"vise",
              "manufacturer":"Example","part_number":"V1"},
  "sources": [{"authority":"manufacturer","title":"V1 data sheet",
               "part_number":"V1","url":"https://example.org/v1",
               "retrieved_at":"2026-01-02T12:00:00Z"}],
  "properties": [{"name":"Body material","value":"Steel","source":0}],
  "profile": {
    "measurements": [
      {"dimension":"clamping_min_mm","value":0,"source":0},
      {"dimension":"clamping_max_mm","value":75,"source":0},
      {"dimension":"jaw_width_mm","value":50,"source":0}
    ],
    "connections": [
      {"side":"presents","interface":{"system":"quick_point","grid_mm":52,"stud_mm":16},"source":0}
    ]
  },
  "files": []
}
```

For a file add `{"name":"model.step","label":"3D model","scope":"part",
"source":0,"file":...}` to `files`, replacing `...` with the complete output
of `inspect`. Use `scope: family` for a shared manual or representative model.
A source number different from inventory needs an explicit `cross_reference`
with `inventory_part_number` and a `basis` explaining the verified order code.
Use `authority: inventory` for unverified label properties only. It cannot
supply engineering data. `supported_models` requires manufacturer evidence.
Do not assign a sibling part's drawing to a product.

```sh
ha-shop catalog publish --input sheet.json --files . --revision 0 --key example-v1
ha-shop catalog changes --after 0 --limit 25
```

Use 0 only for the first publication, then the catalog revision from `init`.
Omit `--files` to reuse staged files. Use plain filenames of letters, digits,
underscores, hyphens and dots. Reuse the key, body and revision only for
identical retries. On 412 read the new sheet and reconcile before publishing.
Changing identity or contradicting verified geometry hides the old sheet
from current results until reconciled. Publishing an identical sheet at its
current revision has no effect. To withdraw an attachment, publish a revision
without it; authenticated readers can still access history.

## Kit holders

From 0.7, a `tool_set` sheet can identify holder models for saved Fusion
setups. Include the manufacturer's listing for the kit itself and a
manufacturer source for each included holder, with a `cross_reference` back
to the kit code. Check that both products share a manufacturer and the kit
actually lists that order code. For example, if source 1 is the holder:

```json
{
  "kit_holders": [
    {"part_number": "CH-64", "gauge_length_mm": 64, "source": 1}
  ]
}
```

Add this field **inside `profile`**. Keep the rest of the sheet. List each
code once, regardless of pack size. Use the holder's published gauge length,
not overall tool length or assembly length. No quantities are accepted.
Cross-references, family files, names and free text alone do not establish
membership. If current kits disagree on gauge, the holder stays in review.
The read API shows up to eight related kits; all are checked for conflicts.

Update the service, companion and CLI before publishing this field. An older
service cannot read the new sheets. Keep a pre-upgrade database backup.

## API and local storage

Use `/v1` directly or `/api/ha_shop/v1` through HA. The [OpenAPI
schema](../openapi/api.json) describes the typed fields and headers.

| Method and path | Meaning |
| --- | --- |
| GET /products/{id}/catalog | Current entry, stale indicator and quoted catalog ETag |
| PUT /assets/{sha256} | Stage 1–67,108,864 bytes as application/octet-stream, fixed Content-Length and lowercase path digest as Idempotency-Key |
| PUT /products/{id}/catalog | Publish JSON with If-Match and Idempotency-Key, after staging files |
| GET /assets/{sha256} | Verified bytes referenced by a committed revision, never a public static URL |
| GET /catalog/fit | One selector: stock_mm, drill_mm (optional depth_mm), with_product, or machine_id |
| GET /catalog/changes | Immutable entries after a sequence, limit 1–100, next_cursor and has_more |

### Fast reads

Reuse one HTTPS connection. Fetch the product sheet directly instead of
listing the inventory for every lookup. It contains file descriptors, not
the binaries. Request gzip (`curl --compressed`) for JSON and for downloads
through Home Assistant. Verify the **decoded** length against `file.bytes`
and the SHA-256 against `file.sha256`. `Content-Length` is the transfer
length and may be absent. The CLI and panel do this for you.

For an attachment you already saved and verified, send its ETag in
`If-None-Match`. A match returns **304** with no body. Shop checks access,
publication and file integrity first. Never reuse a result after a denial.
File validators refer to content, not to the current product revision.

For a PDF viewer or an interrupted download, request a single byte range
such as `Range: bytes=0-65535`. Ranges refer to the original bytes. Expect
**206** with `Content-Range`, or **416** with `bytes */size` outside the file.
To resume, supply the strong ETag of the original file in `If-Range`.
On **200**, replace the partial download rather than appending. Hash the
whole file before using it.

### Offline copies and limits

For offline use, persist both the [inventory feed](architecture.md) and the
catalog cursor independently. Start with the inventory snapshot and catalog
cursor 0. Upsert by product ID and revision. Download only missing hashes and
verify before advancing a page cursor. An inventory edit need not create a
catalog revision. Invalidate on identity or verified geometry changes, and
recheck the current sheet and its revision before using cached data.

Supported files: PDF, STEP/STP, text Parasolid, DXF, PNG, JPEG, WebP and
Fusion tool library JSON. Signature and hash checks establish file identity,
not safety or geometric accuracy. Per sheet: 96 KiB JSON, 48 files, 256 MiB of
referenced bytes. One copy per digest lives in `<database>.assets/`. The 2 GiB
default file budget includes staging. A failed transfer does not publish
bytes. After 24 hours, unreferenced uploads are reclaimed at server startup;
historical references are retained. Re-upload the exact bytes to repair a
damaged file. For 413 check file size and disk budget before retrying.
[Back up and restore the whole data directory](../ha-shop/DOCS.md#specifications-and-backups).
