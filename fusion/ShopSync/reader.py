"""Read saved CAM data via the Fusion desktop API, on Fusion's main thread.

No active-product lookup: with invisible documents the active design may be
an entirely different job. Never save, post, regenerate or select a setup.
"""

from __future__ import annotations

import json
import math
from collections.abc import Iterator
from dataclasses import asdict, dataclass, field
from typing import TYPE_CHECKING, cast
from urllib.parse import urlsplit

from .components import Assembly, Component, integer, positive, text

if TYPE_CHECKING:
    import adsk.cam
    import adsk.core


def label(value: object) -> str:
    return text(value) or "Untitled"


def parameter(item: adsk.cam.Operation | adsk.cam.Tool, name: str) -> float | None:
    # Not every strategy exposes cutting parameters.
    try:
        value = item.parameters.itemByName(name)
        return positive(getattr(value.value, "value", None)) if value else None
    except (AttributeError, RuntimeError):
        return None


def optional_name(item: object) -> str | None:
    return text(getattr(item, "name", None))


@dataclass
class Parts:
    entries: dict[Component, int] = field(default_factory=dict)

    def index(self, part: Component | None) -> int | None:
        if part is None:
            return None
        return self.entries.setdefault(part, len(self.entries))

    def operation(self, op: adsk.cam.Operation) -> dict:
        tool = op.tool
        assembly = Assembly.read(tool.toJson()) if tool else None
        number = integer(parameter(tool, "tool_number")) if tool else None
        if assembly and number and assembly.number and number != assembly.number:
            raise ValueError("Conflicting tool numbers")
        has_path = op.hasToolpath
        return {
            "id": op.operationId,
            "name": label(op.name),
            "strategy": text(op.strategy),
            "has_toolpath": has_path,
            "valid": op.isToolpathValid if has_path else None,
            "suppressed": op.isSuppressed,
            "generating": op.isGenerating,
            "warning": op.hasWarning,
            "error": op.hasError,
            "cutter": self.index(assembly.cutter) if assembly else None,
            "holder": self.index(assembly.holder) if assembly else None,
            "number": (number or assembly.number) if assembly else None,
            "length_offset": assembly.length_offset if assembly else None,
            "diameter_offset": assembly.diameter_offset if assembly else None,
            "assembly_gauge_mm": assembly.assembly_gauge_mm if assembly else None,
            "preset": optional_name(op.toolPreset) if tool else None,
            "spindle_rpm": parameter(op, "tool_spindleSpeed") if tool else None,
            "feed_mm_min": parameter(op, "tool_feedCutting") if tool else None,
        }

    def setup(self, setup: adsk.cam.Setup) -> dict:
        kinds = {0: "milling", 1: "turning", 2: "jet", 3: "additive"}
        modes = {
            0: "fixed_box",
            1: "relative_box",
            2: "fixed_cylinder",
            3: "relative_cylinder",
            4: "fixed_tube",
            5: "relative_tube",
            6: "solid",
            7: "previous_setup",
        }
        machine = setup.machine
        wcs = setup.workCoordinateSystem
        matrix = list(wcs.asArray()) if wcs else None
        if matrix and (len(matrix) != 16 or not all(map(math.isfinite, matrix))):
            raise ValueError("Invalid coordinate system")
        return {
            "id": setup.operationId,
            "name": label(setup.name),
            "kind": kinds.get(setup.operationType, "other"),
            "machine": text(machine.model or machine.description) if machine else None,
            "stock_mode": modes.get(setup.stockMode),
            "material": optional_name(setup.stockMaterial),
            "fixtures": [
                name
                for model in (setup.fixtures or [])
                if (name := optional_name(model))
            ],
            # Native Fusion matrix. Origin is in cm, not mm or document units.
            "wcs_cm": matrix,
            "operations": [
                self.operation(cast("adsk.cam.Operation", op))
                for op in setup.allOperations
            ],
        }


def program(nc: adsk.cam.NCProgram) -> dict:
    post = nc.postConfiguration
    return {
        "id": nc.operationId,
        "name": label(nc.name),
        "post": text(post.description) if post else None,
        # This list preserves repeated instances and the actual posting order.
        "operations": [op.operationId for op in nc.filteredOperations],
    }


def location(source: adsk.core.DataFile) -> list[str]:
    folders = []
    try:
        folder = source.parentFolder
        while folder and not folder.isRoot and len(folders) < 64:
            folders.append(label(folder.name))
            folder = folder.parentFolder
    except (AttributeError, RuntimeError):
        return []
    return list(reversed(folders))


def web_url(source: adsk.core.DataFile) -> str | None:
    # This is the existing, authenticated source page. Never create a share link.
    try:
        value = source.fusionWebURL
        url = urlsplit(value)
        if (
            url.scheme == "https"
            and url.hostname
            and url.hostname.endswith((".autodesk360.com", ".autodesk.com"))
            and not (url.username or url.password or url.port or url.query)
            and len(value.encode()) <= 4096
        ):
            return value
    except (ValueError, AttributeError, RuntimeError):
        pass
    return None


def snapshot(
    document: adsk.core.Document, *, previously_cam: bool = False
) -> dict | None:
    source = document.dataFile
    project = source.parentProject
    try:
        cam = cast(
            "adsk.cam.CAM | None", document.products.itemByProductType("CAMProductType")
        )
    except RuntimeError:
        # The desktop client can raise "failed to find product" rather
        # than return null for a design that has never contained CAM.
        if any(p.productType == "CAMProductType" for p in document.products):
            raise
        cam = None
    if not previously_cam and (not cam or not cam.setups.count):
        return None
    parts = Parts()
    setups = [parts.setup(setup) for setup in cam.setups] if cam else []
    return {
        "schema": 1,
        "hub_id": project.parentHub.id,
        "project_id": project.id,
        "project": label(project.name),
        "folders": location(source),
        "web_url": web_url(source),
        "modified": getattr(source, "dateModified", None),
        "file_id": source.id,
        "name": label(source.name),
        "version_id": source.versionId,
        "version": source.versionNumber,
        "outdated_references": source.hasOutofDateChildReferences,
        "setups": setups,
        "components": [asdict(part) for part in parts.entries],
        "programs": [program(nc) for nc in cam.ncPrograms] if cam and setups else [],
    }


class Skipped(Exception):
    """A specific document could not be read safely."""


def current(document: adsk.core.Document, file_id: str, version: str) -> None:
    source = document.dataFile
    if (
        document.isModified
        or not source
        or source.id != file_id
        or source.versionId != version
        or source.versionNumber != source.latestVersionNumber
        or not source.isComplete
    ):
        raise Skipped("Changed, unsaved or still uploading")


def read_saved(
    app: adsk.core.Application,
    source: adsk.core.DataFile,
    *,
    previously_cam: bool = False,
) -> dict | None:
    file_id, version = source.id, source.versionId
    if not source.isComplete or source.versionNumber != source.latestVersionNumber:
        raise Skipped("Not the latest saved version")
    for existing in app.documents:
        data = existing.dataFile
        if data and data.id == file_id:
            current(existing, file_id, version)
            result = snapshot(existing, previously_cam=previously_cam)
            current(existing, file_id, version)
            return result
    if source.isInUse:
        raise Skipped("In use by another editor")
    document = app.documents.open(source, False)
    if not document:
        raise Skipped("Could not open design")
    try:
        current(document, file_id, version)
        result = snapshot(document, previously_cam=previously_cam)
        current(document, file_id, version)
        return result
    finally:
        # Never close anything open before the scan, visible to an editor, or
        # changed by Fusion or another add-in while reading the design.
        if document.isVisible or document.isModified:
            raise Skipped("Left open for review")
        if not document.close(False):
            raise Skipped("Could not close scan document")


@dataclass
class Scan:
    hub: str
    projects: int = 0
    total: int = 0
    designs: int = 0
    documents: int = 0
    setups: int = 0
    operations: int = 0
    reused: int = 0
    issues: list[tuple[str, str]] = field(default_factory=list)

    def check(self, app: adsk.core.Application) -> None:
        if app.isOffLine or app.data.activeHub.id != self.hub:
            raise Skipped("Select the same online hub throughout the scan")

    def discover(
        self, app: adsk.core.Application
    ) -> Iterator[list[adsk.core.DataFile]]:
        seen: set[str] = set()
        self.check(app)
        for project in app.data.activeHub.dataProjects:
            self.check(app)
            self.projects += 1
            try:
                folders = [project.rootFolder]
            except RuntimeError:
                self.issues.append((label(project.name), "Could not access project"))
                continue
            while folders:
                self.check(app)
                folder = folders.pop()
                try:
                    folders.extend(folder.dataFolders)
                    files = list(folder.dataFiles)
                except RuntimeError:
                    self.issues.append((label(folder.name), "Could not read folder"))
                    continue
                batch = []
                for source in files:
                    try:
                        if source.fileExtension.lower() not in {"f3d", "f3z"}:
                            continue
                        if source.id not in seen:
                            seen.add(source.id)
                            batch.append(source)
                            self.total += 1
                    except RuntimeError:
                        self.issues.append(("Design", "Could not read file details"))
                yield batch

    def collect(
        self, app: adsk.core.Application, cache: dict | None = None
    ) -> Iterator[bytes | None]:
        """Yield between folders and designs so the custom event can return."""
        pending = []
        for batch in self.discover(app):
            pending.extend(batch)
            yield None
        previous = cache.copy() if cache is not None else {}
        if cache is not None:
            cache.clear()
        for source in pending:
            self.check(app)
            self.designs += 1
            name = "Design"
            try:
                name = label(source.name)
                if source.parentProject.parentHub.id != self.hub:
                    raise Skipped("Different hub")
                file_id, version = source.id, source.versionId
                old = previous.get(file_id)
                if isinstance(old, dict) and cache is not None:
                    # If this version is still uploading or temporarily busy,
                    # keep the old CAM marker for a later removal scan. Never
                    # emit the old version for the busy design.
                    cache[file_id] = old
                if (
                    not source.isComplete
                    or source.versionNumber != source.latestVersionNumber
                ):
                    raise Skipped("Not the latest saved version")
                saved = old.get("document") if isinstance(old, dict) else None
                # Reuse only after rediscovery through this account's current
                # permissions. Never emit cached rows for inaccessible files.
                if (
                    isinstance(old, dict)
                    and old.get("version") == version
                    and "document" in old
                    and (
                        saved is None
                        or (
                            isinstance(saved, dict)
                            and saved.get("file_id") == file_id
                            and saved.get("version_id") == version
                            and saved.get("hub_id") == self.hub
                            and saved.get("version") == source.versionNumber
                        )
                    )
                ):
                    data = saved
                    self.reused += 1
                else:
                    data = read_saved(app, source, previously_cam=bool(saved))
                self.check(app)
                if data is not None:
                    if (
                        data["hub_id"] != self.hub
                        or data["file_id"] != file_id
                        or data["version_id"] != version
                    ):
                        raise Skipped("Design changed during scan")
                    line = json.dumps(
                        data, ensure_ascii=False, allow_nan=False, separators=(",", ":")
                    ).encode()
                    if len(line) > 1024 * 1024:
                        raise Skipped("Design exceeds the Shop request limit")
                    self.documents += 1
                    self.setups += len(data["setups"])
                    self.operations += sum(len(s["operations"]) for s in data["setups"])
                    yield line + b"\n"
                if cache is not None:
                    cache[file_id] = {"version": version, "document": data}
            except Skipped as error:
                self.issues.append((name, str(error)))
            except Exception:
                # No provider exceptions, private URLs or paths in logs.
                self.issues.append((name, "Could not read CAM data"))
            yield None
        self.check(app)
