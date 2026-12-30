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
  Filter by manufacturer, location, category and status. Add a bin of interchangeable
  pieces or an individual serialized asset.
- **Machines** comes from [Haas Stats](https://github.com/KittyCAD/haas-stats).
  Select the machine and its reported tool number, then choose the part.
  For a partially paired assembly, tap **Pair inventory** to add the missing
  part. Dashed parts are unpaired. The schematic is not a fit check.
  Machines cannot be created or edited here, including through the API or Ramp.
- **Already installed** records one piece found on the machine. No spare is
  deducted and a pending Ramp count stays pending. **Use 1 spare** instead moves
  one available piece out of its bin. Either the holder or cutter can come first.
- Only know the machine? Open the item, **Pair to machine**, select the machine
  and leave the position blank. Confirm **Already installed**. Choose **Add
  position** later, or pick this same tool from the reported number. This
  locates the same piece without recording it twice. Undo corrects a mistake;
  **Remove** means a real piece was returned to the bin.
- Open an item and select **Report broken**. Choose a spare or the exact machine
  and slot. Only that piece moves to broken stock. Repair, discard, request a
  reorder or undo the latest operator change. The history remains intact.
- A purchase is not a count. Ramp lines first appear under **Needs count**.
  Count only usable, unmounted pieces. Broken and installed pieces stay separate.
  On repeat scans, `ha-shop ramp scan --new-only` checks saved sources and
  leaves changed or ambiguous receipts for [review](docs/ramp.md#repeat-scans).
- The optional [Fusion add-in](fusion/) syncs verified stock or paired assemblies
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
ha-shop machines
# Example: Haas Stats reports tool 4 on mill-1.
ha-shop add --id bit-6 --name '6 mm stub drill' --kind drill --quantity 4 --location 'A2'
# Observe an installed piece without reducing the four spares.
ha-shop install bit-6 --machine mill-1 --slot T04 --already-installed
# Or omit --slot and use this later: ha-shop assign-slot bit-6 --machine mill-1 --slot T04
# For a fresh install from counted stock, omit --already-installed.
ha-shop tools mill-1
ha-shop broke bit-6 --machine mill-1 --slot T04 --note 'Chipped edge'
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

Omit `mount` for a spare. To record an existing placement, use
`"action": "already_installed"` with that same mount. Omitting only its
`slot` records one confirmed piece on the specified machine in `item.unslotted`.
Use `assign_slot` with both fields to locate it. Only `install` debits a spare.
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
