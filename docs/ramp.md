# Ramp receipt intake

Ramp is the only purchase importer. It runs on the operator's machine using
the Ramp CLI in production with machine-readable output. It needs read access to
transactions and receipts. Scans do not open a browser, download receipt files,
write to Ramp or switch between credentials. Only one profile is used per scan:

- **Standalone agent** (default): use the existing agent login.
- **Google or other SSO**: sign in with
  `ramp --env production auth login --read-only`. Verify the work account with
  `ramp --env production --profile human users me --rationale 'Check the work account before inventory intake'`, then explicitly pass
  `--profile human` to `ha-shop ramp scan`. The CLI still uses Ramp's agent
  output mode. It never falls back to a human login when an agent fails.

## Backfill

Use a private, access-restricted directory outside the checkout. The environment
for the native or HA transport is described in the [README](../README.md).

```sh
umask 077
review_dir="$(mktemp -d)"
ramp --profile agent --env production --no-input auth status
# For SSO, check --profile human above and add --profile human to the scan.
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
contact Shop unless you opt into the source check below. Its stderr summary identifies non-itemized receipts, missing
metadata and excluded lines. A provider failure stops the run rather than
presenting a partial scan as complete. Access limitations, returns, missing
attachments and unstructured receipts still require reconciliation.

## Repeat scans

Use `ha-shop ramp scan --new-only` with the same profile and filters. It sends
only opaque source keys and line positions to `POST /v1/imports/check` using
the operator's Shop connection. It omits confirmed duplicates and leaves
uncertain lines in the review file. A check never writes to Shop. Regardless
of this flag, preview and apply enforce the same ledger inside the transaction.

Shop remembers the receipt, original row, observed contents, and parent
transaction or reimbursement as hashes, not provider IDs. The same line is
recognized after a reviewer renames it or counts the bin. Two identical lines
on one receipt are two purchases. A second upload on that payment with the
same lines, even in another order, is a duplicate. A repeat order on another
payment is **not** a duplicate just because the SKU matches. Overlapping
attachments with different sets of lines or quantities stay in review.

If a later scan supplies a payment link for a previously saved receipt,
`--new-only` keeps that row for review. Applying the unchanged row attaches
the link without incrementing inventory or adding a purchase event. Checks
keep all receipts for a payment together. A payment with more than 500 lines
bypasses automatic filtering: review it as a whole before splitting a batch.

Keep `source_key` and `source` intact. To resolve another attachment after
checking it against the original in Ramp, set `resolution` on the affected line:

- `{"action":"duplicate_of","source_key":"<original line key>"}` links an
  alternate scan, including across split charges. Put the original first or
  use a previously applied source key. Do not set `item_id` on an alias.
- `{"action":"distinct"}` confirms a separate delivery on that same payment.
  It cannot overwrite a changed row at an already recorded receipt position.

Re-preview before applying. Linked scans add no quantity or stock event.
Never assume a different description on the same charge is the same item:
the prior source in a conflict is context, not a recommendation. A saved
`receipts get` response may lack the parent transaction; prefer a live scan
for comparison across attachments. Legacy receipt keys continue to work.

## Review before writing

1. Inspect the local candidates. Remove unrelated purchases, returns, duplicate
   attachments, non-inventory charges and personal details. Check each name,
   quantity, unit, category and manufacturer's part number. Do not turn a pack
   into pieces without evidence. Use null for unclear quantities.
2. Keep each opaque `source_key` unchanged. It identifies a receipt and its
   original line position, not the description. Reordered OCR content needs human
   review. The exact normalized manufacturer + part number can match one bin;
   never infer placement, serial number, geometry or a machine slot from a SKU.
   Specify an existing `item_id` to resolve an ambiguous bin by hand. A
   conflicting kind, manufacturer or part number still blocks the import.
   Limit each reviewed file to 500 lines and 1 MiB. Keep batches private.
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

4. Applying a known quantity adds that many available units **once**. Do not
   also receive the same delivery. A missing quantity leaves availability alone
   and sets **Needs count**. A later delivery doesn't clear that missing count.
   For a correction, choose **Adjust count** (or **Confirm count**) or run
   `ha-shop count ITEM_ID NUMBER`. Enter the total usable spares, excluding
   installed and broken pieces. Zero is valid.

Since 0.4.0, a new preview is required for a batch previewed on an older
server. Retrying a committed batch with its original key and body is safe.
Upgrading never credits old pending purchases on top of later counts or
placements. Reconcile those older bins with **Confirm count**.

Shop receives only the opaque line key and reviewed item fields. Raw receipts,
provider IDs, files, prices, personal data and signed links do not belong in
Shop, HA state, screenshots or the public repository.
