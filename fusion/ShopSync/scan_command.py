"""Native Fusion command. All Autodesk data access runs on the UI thread."""

from __future__ import annotations

import threading
from collections.abc import Generator
from pathlib import Path
from typing import cast
from uuid import uuid4

import adsk.core

from .reader import Scan, Skipped
from .transfer import cache_path, destination, export, upload

EVENT = "KittyCAD_Shop_ReadSavedSetups"


class Advance(adsk.core.CustomEventHandler):
    scan: Scan
    path: Path

    def __init__(self, app: adsk.core.Application) -> None:
        super().__init__()
        self.app = app
        self.ui = app.userInterface
        self.steps: Generator[None, None, None] | None = None
        self.host: str | None = None
        self.sent: bool | None = None
        self.stopped = threading.Event()
        self.progress = self.ui.createProgressDialog()
        self.event = app.registerCustomEvent(EVENT)
        self.event.add(self)

    def start(self) -> None:
        if self.steps is not None:
            self.ui.messageBox("A Shop scan is already in progress.")
            return
        if self.app.isOffLine:
            self.ui.messageBox("Go online to read the latest saved versions.")
            return
        hub = self.app.data.activeHub
        text = (
            f"Read saved setups across accessible projects in {hub.name}?\n\n"
            "Includes design names, operations, tools, holders and program order. "
            "No changes to designs, libraries, inventory or machines."
        )
        self.host = destination()
        self.sent = None
        if self.host:
            answer = self.ui.messageBox(
                f"{text}\n\nYes: send to Shop at {self.host}.\n"
                "No: save a private scan file instead.",
                "Shop",
                cast(
                    "adsk.core.MessageBoxButtonTypes",
                    adsk.core.MessageBoxButtonTypes.YesNoCancelButtonType,
                ),
            )
            if answer == adsk.core.DialogResults.DialogNo:
                self.host = None
            elif answer != adsk.core.DialogResults.DialogYes:
                return
        elif (
            self.ui.messageBox(
                text,
                "Shop",
                cast(
                    "adsk.core.MessageBoxButtonTypes",
                    adsk.core.MessageBoxButtonTypes.OKCancelButtonType,
                ),
            )
            != adsk.core.DialogResults.DialogOK
        ):
            return
        cache = cache_path(self.app.userId, hub.id)
        if self.host:
            cache.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            self.path = cache.parent / f"shop-{uuid4().hex}.jsonl"
        else:
            dialog = self.ui.createFileDialog()
            dialog.title = "Save private Shop scan"
            dialog.filter = "Shop scan (*.jsonl)"
            dialog.initialFilename = "shop-setups.jsonl"
            if dialog.showSave() != adsk.core.DialogResults.DialogOK:
                return
            self.path = Path(dialog.filename)
            if self.path.suffix.lower() != ".jsonl":
                self.ui.messageBox("Choose a .jsonl scan file.")
                return
        self.scan = Scan(hub.id)
        self.steps = export(self.app, self.scan, self.path, cache)
        self.progress.isCancelButtonShown = True
        self.progress.show("Shop", "Finding saved designs…", 0, 1, 0)
        # Opening and closing documents is not allowed inside execute.
        self.app.fireCustomEvent(EVENT)

    def finish(self, message: str) -> None:
        if self.steps is not None:
            self.steps.close()
            self.steps = None
        self.progress.hide()
        if message:
            self.ui.messageBox(message, "Shop")

    def send(self) -> None:
        if self.host:
            self.sent = upload(self.path, self.host)
            if not self.stopped.is_set():
                # The sole Fusion API call permitted from this worker.
                self.app.fireCustomEvent(EVENT)

    def report(self) -> None:
        s = self.scan
        summary = (
            f"{s.documents} designs · {s.setups} setups · {s.operations} operations"
        )
        if s.reused:
            summary += f"\nReused {s.reused} unchanged saved designs."
        if s.issues:
            summary += f"\nSkipped {len(s.issues)}. Retry when available."
            summary += "".join(f"\n{name}: {reason}" for name, reason in s.issues[:4])
        if not s.documents:
            result = "No saved setups found. No scan file was replaced."
        elif self.sent is True:
            self.path.unlink(missing_ok=True)
            result = "Imported. Review matches in Shop → Setups."
        elif self.sent is False:
            result = (
                f"Import incomplete. Retry the same file in Shop → Setups:\n{self.path}"
            )
        else:
            result = "Saved. In Shop → Setups, choose Import scan."
        self.finish(f"{result}\n\n{summary}")

    def notify(self, eventArgs: adsk.core.CustomEventArgs) -> None:
        if self.steps is None:
            return
        try:
            if self.sent is not None:
                self.report()
                return
            if self.progress.wasCancelled:
                self.finish("Scan canceled. No scan file was replaced.")
                return
            try:
                next(self.steps)
            except StopIteration:
                if self.host and self.scan.documents:
                    self.progress.isCancelButtonShown = False
                    self.progress.message = "Sending saved setups to Shop…"
                    threading.Thread(target=self.send, daemon=True).start()
                else:
                    self.report()
                return
            if self.scan.designs:
                self.progress.maximumValue = self.scan.total + 1
                self.progress.progressValue = self.scan.designs
                self.progress.message = (
                    f"Read {self.scan.designs} of {self.scan.total} designs · "
                    f"{self.scan.setups} setups"
                )
            self.app.fireCustomEvent(EVENT)
        except Skipped as exc:
            self.finish(str(exc))
        except Exception:
            self.finish(
                "Could not complete the scan. Check access and the output folder."
            )

    def stop(self) -> None:
        self.stopped.set()
        self.finish("")
        self.app.unregisterCustomEvent(EVENT)


class ScanCommand(adsk.core.CommandEventHandler):
    def __init__(self, advance: Advance) -> None:
        super().__init__()
        self.advance = advance

    def notify(self, eventArgs: adsk.core.CommandEventArgs) -> None:
        try:
            self.advance.start()
        except Exception:
            self.advance.finish(
                "Could not start the scan. Check the active hub and output folder."
            )
