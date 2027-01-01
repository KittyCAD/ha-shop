# Changelog

## 0.7.0

- **Setups** identifies holders listed in a kit by manufacturer, part number
  and gauge length. **View kits** opens the parent sets. No loose holders
  are added to inventory, even when several kits list the same model.
- **Review matches** and `ha-shop fusion review` skip identified kit holders.
  Use **Kit matches** or `ha-shop fusion review --all --json` to see them.
- Upgrade the service, companion and CLI before publishing kit membership.
  Back up the database first. Older versions cannot read the new sheets.

## 0.6.0

- Scan saved Fusion setups and review operation order, toolpath status,
  cutters and holders in **Setups**. Match a product once across designs.
  Scans never post programs, change inventory or pair machine slots.
- Import or inspect the same snapshots with `ha-shop fusion` and the API.
- For the separate, optional machine library sync, pin each reviewed assembly
  export with its SHA-256. A tool number alone cannot identify an assembly.

## 0.5.2

- Transfer smaller specifications and model files through Home Assistant.
  The panel shows download progress and verifies the decoded file before saving.
- Recheck a saved file without transferring it again or fetch part of a file
  with a byte range. Both paths still require access and a verified file.

## 0.5.1

- Show collet sizes together so matching equipment is easier to reach.
- Skip offscreen row layout while filtering large inventories.

## 0.5.0

- Open **Specifications & files** for cited data, matching equipment
  and downloadable local copies of drawings, manuals and CAD models.
- Screen stock width and drill diameter from Filters. The API and CLI also
  screen interfaces, supported machine models and documented drilling depth.
- Publish versioned sheets and files independently of inventory and Fusion.
  Back up the data directory before updating the server and companion together.

## 0.4.0

- Apply reviewed Ramp quantities directly to stock. Correct counts on the
  item without changing installed or broken pieces.
- Filter inventory by machine and availability, find a tool number or pocket,
  and see partial assemblies in compact App Kit rows.
- Install a spare without a tool number. Assign the number later without
  deducting a second piece.
- Report a break from the slot, optionally replace a tool with an identical
  spare, undo a mistake or request a reorder.

## 0.3.1

- Draw tool previews as you scroll. Search by part number with or without
  dashes, by size like `3mm`, or by tool number like `T04`.
- Clear inventory and pending edits when HA access changes. Keep a late
  response from closing the next edit or showing a removed holder.
- Keep confirmed pairings visible on a failed refresh, without offering old
  slots as live. Expire each controller report independently for Shop and CAM.
- Replay an HA break report even when the action looked up its own revision.
- Show workholding separately from numbered tools in the CLI. Check server
  health on the configured IPv4 or IPv6 listener.

## 0.3.0

- Record a piece already on a machine without subtracting a spare. Start
  from the tool or machine, and add a missing tool number later.
- Keep uncounted bins separate from confirmed machine assemblies in Fusion.
- Reject stale tool selections, ignore conflicting mill pockets and keep the
  holder reusable when the cutter type changes.
- Link late Ramp payment references without recounting. Compare whole
  attachments so a shared line never hides a different order.

## 0.2.0

- Remember Ramp sources and alternate scans across restarts. Check for new
  purchases without sending raw receipts, prices, or names to Shop.
- Select an explicit read-only SSO profile for Ramp scans.
- Distinguish hand, measuring and power tools, sets, accessories and thread mills.
  Kits and hand tools cannot be mounted in a machine slot.
- Reuse unchanged inventory cards while searching and refreshing the gallery.
- Include the optional Fusion add-in and build the Supervisor app from the
  release's verified Linux binaries.

## 0.1.0

- Track shop inventory, reusable product definitions and confirmed placements.
- Report a broken piece, repair, count, retire and undo operator changes.
- Preview and apply reviewed Ramp receipts without inflating usable stock.
- Add an HA App Kit sidebar, native HA action, dashboard sensors and a CLI.
- Publish the authenticated API and replayable event stream.
