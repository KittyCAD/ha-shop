"""Fusion add-in. Sync is an explicit, one-way command, never a document edit."""

from __future__ import annotations

from pathlib import Path

import adsk.cam
import adsk.core

from .sync import SyncError, inventory, load_source, publish, select

COMMAND = "KittyCAD_HomeAssistant_ShopSync"
PANEL = "SolidScriptsAddinsPanel"
_handlers: list[object] = []


def sync() -> str:
    root = Path.home() / ".config" / "ha-shop" / "fusion"
    if not (root / "bindings.json").is_file():
        raise SyncError("Set up ~/.config/ha-shop/fusion/bindings.json first.")
    source = load_source(root)
    matches = select(source, inventory(source.machine))
    result = adsk.cam.ToolLibrary.createEmpty()
    for binding in matches:
        origin = adsk.cam.ToolLibrary.createFromJson(binding.definition)
        if not origin or origin.count != 1:
            raise SyncError("Each reviewed export must contain exactly one tool.")
        tool = origin.item(0)
        if binding.slot is not None:
            parameter = tool.parameters.itemByName("tool_number")
            if not parameter or parameter.value.value != int(binding.slot[1:]):
                raise SyncError("Tool number differs from the approved slot.")
        if not result.add(tool):
            raise SyncError("Fusion rejected a reviewed tool.")
    if result.count != len(matches):
        raise SyncError("The library count did not match verified inventory.")
    libraries = adsk.cam.CAMManager.get().libraryManager.toolLibraries
    local = libraries.urlByLocation(adsk.cam.LibraryLocations.LocalLibraryLocation)
    message = publish(root, libraries, local, result, source.machine)
    return f"{message}. {len(matches)} of {len(source.tools)} bindings available."


class Execute(adsk.core.CommandEventHandler):
    def notify(self, args: adsk.core.CommandEventArgs) -> None:
        ui = adsk.core.Application.get().userInterface
        try:
            message = sync()
        except SyncError as error:
            message = str(error)
        except Exception:
            # Never include process output, local paths or tool data in logs.
            message = "Sync failed. Check the CLI, reviewed exports and local library."
        ui.messageBox(message, "Shop")


class Created(adsk.core.CommandCreatedEventHandler):
    def __init__(self) -> None:
        super().__init__()
        self.execute = Execute()

    def notify(self, args: adsk.core.CommandCreatedEventArgs) -> None:
        args.command.execute.add(self.execute)


def run(context: object) -> None:
    ui = adsk.core.Application.get().userInterface
    panel = ui.allToolbarPanels.itemById(PANEL)
    if not panel:
        ui.messageBox("Open the Design workspace before loading Shop.")
        return
    definition = ui.commandDefinitions.addButtonDefinition(
        COMMAND, "Sync Shop tools", "Refresh the managed local library from Shop"
    )
    created = Created()
    definition.commandCreated.add(created)
    _handlers.append(created)
    panel.controls.addCommand(definition)


def stop(context: object) -> None:
    ui = adsk.core.Application.get().userInterface
    panel = ui.allToolbarPanels.itemById(PANEL)
    control = panel.controls.itemById(COMMAND) if panel else None
    if control:
        control.deleteMe()
    definition = ui.commandDefinitions.itemById(COMMAND)
    if definition:
        definition.deleteMe()
    _handlers.clear()
