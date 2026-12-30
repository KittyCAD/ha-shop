# Shop Sync for Autodesk Fusion

**Sync Shop tools** reads current Home Assistant inventory through the installed
`ha-shop` CLI. It maintains a separate local tool library. Nothing is written to
Home Assistant, an open document, a controller or a cloud library. The command
runs only when selected. Updating a library does not replace tools already copied
to a CAM document.

## Setup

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

   ```json
   {
     "machine":"mill-1",
     "tools":[{"product":"drill-6","holder":"chuck-32","slot":"T4","export":"stub-drill-in-er32"}]
   }
   ```

4. Extract [ShopSync.zip](https://github.com/KittyCAD/ha-shop/releases/latest/download/ShopSync.zip)
   or use this checkout's `fusion/ShopSync` folder. In Fusion's
   **Scripts and Add-Ins**, add the `ShopSync` directory and run
   the add-in. Invoke **Sync Shop tools** in the Design workspace's add-ins
   panel. Review the local library and physical setup before using any tools.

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
