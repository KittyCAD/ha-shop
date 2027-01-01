# Shop

Find the right drill, see which machine it is in and report a broken one without
losing track of its holder. Shop is a local inventory service with a Home Assistant
sidebar, JSON API and CLI. No controller writes, no automated orders and no finance
credentials in Home Assistant.

**[Install](ha-shop/DOCS.md)** · **[API](openapi/api.json)** · **[Ramp intake](docs/ramp.md)** · **[Fusion add-in](fusion/)** · **[Architecture](docs/architecture.md)**

## Using it

- In **Inventory**, search by name, part, location, serial, machine ID or slot.
  Both Inventory and the pairing picker accept shorthand: `DR06` finds
  `DR-06`, `3mm` finds `3 mm`, and `T04` finds `T4`.
  Filter by machine, availability, category, manufacturer, location or status.
  Remove a filter by tapping its label. Add a bin of interchangeable
  pieces or an individual serialized asset.
- **Filters → Find a fit** screens vises by stock width or drills by nominal
  diameter. **Installed on** is a placement, not a compatibility claim.
  Open **Specifications & files** for [catalog](docs/catalog.md) data, sources,
  local models and drawings, or **Matching equipment** for mating interfaces.
- **Machines** comes from [Haas Stats](https://github.com/KittyCAD/haas-stats).
  Select the machine and its reported tool number, then choose the part.
  For a partially paired assembly, tap **Pair inventory** to add the missing
  part. Dashed parts are unpaired. The schematic is not a fit check.
  Machines cannot be created or edited here, including through the API or Ramp.
  Search the tool table by number, pocket, name or part. Filter for unpaired,
  partial or complete assemblies, or just the pairings to check.
- **Use 1 spare** moves one available piece to the machine. Either the holder
  or cutter can come first. If you found an extra piece that wasn't included
  in the stock count, use **Pair extra** (**Already installed** at zero).
- Only know the machine? Open the item, **Pair to machine**, choose the machine,
  leave the position blank and save. Choose **Add position** later or select
  that tool from the reported number. Locating it doesn't use another spare.
  **Return to stock** puts a usable piece back in the bin.
- For a failed cutter, open its slot and choose **Report broken → Mark broken**.
  The holder stays put. If you already fitted an identical spare, check the
  replacement option and tap **Log swap**. From inventory, select a piece
  when more than one is possible. Undo mistakes, repair or discard broken
  pieces, and flag reorders without placing an order.
- Applying reviewed Ramp lines adds the stated quantities to available stock.
  **Adjust count** corrects usable spares without changing installed or broken
  pieces. Missing quantities still appear under **Needs count**.
  On repeat scans, `ha-shop ramp scan --new-only` checks saved sources and
  leaves changed or ambiguous receipts for [review](docs/ramp.md#repeat-scans).
- **Setups** reads saved designs from the [Fusion add-in](fusion/). Search
  operations, check toolpath status and match each cutter or holder once.
  A saved setup never changes stock or what the machine reports.
- Separately, the add-in syncs verified stock or paired assemblies
  into its own local tool library. It uses reviewed Fusion definitions, not
  guessed geometry, and never changes an open document.

### CLI

Install the native binary from [Releases](https://github.com/KittyCAD/ha-shop/releases)
or run `nix profile install github:KittyCAD/ha-shop#ha-shop`. Select the work
instance explicitly. Set `HOME_ASSISTANT_URL` and inject `HOME_ASSISTANT_TOKEN`
or `HOME_ASSISTANT_TOKEN_FILE` through your credential manager.

```sh
export SHOP_TRANSPORT=home-assistant
ha-shop list
ha-shop list --kind drill --available
ha-shop list --manufacturer 'LANG Technik'
ha-shop catalog fit --stock-mm 50
ha-shop catalog fit --drill-mm 6 --depth-mm 12 --json
ha-shop machines
ha-shop fusion list
ha-shop fusion review --json
# Example: Haas Stats reports tool 4 on mill-1.
ha-shop add --id bit-6 --name '6 mm stub drill' --kind drill --quantity 4 --location 'A2'
# Move one of the four to the mill. If known, pass --slot T04 on install instead.
ha-shop install bit-6 --machine mill-1
ha-shop assign-slot bit-6 --machine mill-1 --slot T04
# Only for an extra piece outside the count, use install --already-installed.
ha-shop tools mill-1
ha-shop broke bit-6 --machine mill-1 --slot T04 --note 'Chipped edge'
# If an identical spare was fitted, include --replace in that same command.
ha-shop history bit-6
ha-shop reorder bit-6
ha-shop list --needs-count --json
```

The default native transport uses `SHOP_URL` and `SHOP_TOKEN` (or
`SHOP_TOKEN_FILE`). It never falls back to HA credentials. Use HTTPS except
on loopback. The table is for humans; `--json` includes stock revisions and the
snapshot cursor. `create`, `revise` and `event` accept JSON on stdin or by
`--input`. Pass `--revision` and `--key` to repeat a write unambiguously.

### API

An authenticated `GET /v1/inventory` returns a consistent snapshot. Save its
cursor and page through `GET /v1/changes?after=…&limit=100` until `has_more`
is false. For HA clients prepend `/api/ha_shop`. No Ramp account is required
to use the inventory or to add an item by API.

For a stock change, send a unique `Idempotency-Key` and the item's quoted
revision from the ETag as `If-Match`. An identical retry returns the original
result. A stale revision returns 412, not a second decrement. Example body
for `POST /v1/inventory/bit-6/events`:

```json
{
  "change": { "action": "break", "mount": { "machine_id": "mill-1", "slot": "T04" } },
  "note": "Chipped edge"
}
```

Omit `mount` for a broken spare. Use `replace_broken` with a mount if a spare
from this bin has already replaced the broken piece. It records both changes
atomically. Use `install` to move a spare to the machine, or `already_installed`
only for a piece not included in stock. Both allow omitting `slot`: the piece
is in `item.unslotted` until `assign_slot` names the position. That last step
does not debit a spare.
For a live slot, include `"expected_tool":{"tool_type":"Drill"}` alongside
`change` with the observed type (null if unknown). A changed or missing report
requires review; a pocket move is fine. After checking the same physical
cutter against a new type, send `confirm_slot` with the numbered mount and a
non-null `expected_tool.tool_type`. This does not change the stock balance.

[Full contract](openapi/api.json) including product
dimensions, per-machine tools, atomic import review, and all stock actions.

## Development

```sh
nix develop
just check
just security
just integration-zip
```

The Rust UI, Supervisor runtime and HA companion helpers pin the same tagged
[HA App Kit](https://github.com/jessfraz/ha-app-kit) release. The integration
archive is generated from tracked files and the locked Kit. The release checks
start the real Rust service, drive the CLI and HA Core over HTTP, exercise the
sidebar on regular Chrome, inspect SQLite query plans and smoke-test both Linux
architectures. Run `just openapi` after API changes.

Use fictional records in tests and examples. Never commit a live inventory,
receipts, OCR exports, pairing files, tokens, controller addresses or backups.
Keep runtime files and review batches outside the checkout.
