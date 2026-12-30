# Ramp receipt intake

Ramp is the only purchase importer. It runs on the operator's machine using
the **production agent** profile of the Ramp CLI. It needs access to read the
relevant transactions and receipts. It does not open a browser, switch profiles,
use the human profile, download receipt files or write to Ramp.

## Backfill

Use a private, access-restricted directory outside the checkout. The environment
for the native or HA transport is described in the [README](../README.md).

```sh
umask 077
review_dir="$(mktemp -d)"
ramp --profile agent --env production --no-input auth status
ha-shop ramp scan --all-receipts \
    --search 'CNC end mills, drills, collets and holders' \
    --search 'LANG Technik clamping, vises, jaws and plates' \
    > "$review_dir/candidates.json"
```

By default the scanner walks the accessible cleared business transactions by
cursor, selecting likely shop suppliers and allocations. Add names with repeated
`--merchant`. `--all-receipts` inspects the other vendors' attached receipts
for recognized tool lines as well. Every `--search` also looks for attached
receipts on transactions and reimbursements using Ramp's bounded OCR index.
This supplemental search is not a complete purchasing ledger (at most 100
candidates per query). Split large searches with `--start-at` and `--end-at`
using ISO 8601 timestamps with a timezone. The end is exclusive. These bounds
refer to transaction time for card purchases and upload time for OCR search.

For a previously fetched private `ramp receipts get` JSON response, run
`ha-shop ramp scan --input /path/to/private-response`. A scan does not
contact Shop. Its stderr summary identifies non-itemized receipts, missing
metadata and excluded lines. A provider failure stops the run rather than
presenting a partial scan as complete. Access limitations, returns, missing
attachments and unstructured receipts still require reconciliation.

## Review before writing

1. Inspect the local candidates. Remove unrelated purchases, returns, duplicate
   attachments, non-inventory charges and personal details. Check each name,
   quantity, unit, category and manufacturer's part number. Do not turn a pack
   into pieces without evidence. Use null for unclear quantities.
2. Keep each opaque `source_key` unchanged. It identifies a receipt and its
   original line position, not the description. Reordered OCR content needs human
   review. The exact normalized manufacturer + part number can match one bin;
   never infer placement, serial number, geometry or a machine slot from a SKU.
   Specify an existing `item_id` to resolve an ambiguous bin by hand. Limit
   each reviewed file to 500 lines and 1 MiB. Keep batches private.
3. Preview the reviewed JSON. This transaction is rolled back. The result for
   each zero-based line is `new`, `match`, `duplicate` or `conflict`.

```sh
ha-shop ramp preview --input "$review_dir/candidates.json"
ha-shop ramp apply --input "$review_dir/candidates.json" --review REVIEW_DIGEST --key intake-001
ha-shop list --needs-count
```

Replace `REVIEW_DIGEST` with the digest from that preview. It binds the file
and matched revisions. Conflicts reject the entire batch. Retry a lost response
with the same key and body. A new preview skips unchanged lines, even after a
physical count. Changed data under an imported key is a conflict, not an update.

4. At the bin, confirm the usable, unmounted quantity with
   `ha-shop count ITEM_ID NUMBER` or **Confirm count**. The count replaces the
   available value and clears that bin's pending purchases. **Receive** instead
   increments stock and is intended for another, physically verified delivery.

Shop receives only the opaque line key and reviewed item fields. Raw receipts,
provider IDs, files, prices, personal data and signed links do not belong in
Shop, HA state, screenshots or the public repository.
