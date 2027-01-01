"""One-way projection of confirmed Shop stock into a managed local CAM library.

The source definitions are operator-reviewed Fusion exports. Receipt text,
reported types and schematic proportions are never converted to CAM geometry.
"""

from __future__ import annotations

import hashlib
import json
import os
import re
import shutil
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Protocol

from .components import Assembly

CUTTERS = frozenset(
    {
        "drill",
        "spot_drill",
        "end_mill",
        "face_mill",
        "chamfer_mill",
        "thread_mill",
        "tap",
        "reamer",
        "insert",
        "assembly",
    }
)
HOLDERS = frozenset({"holder", "collet", "extension"})
ID = re.compile(r"[A-Za-z0-9_-]{1,96}")


class SyncError(Exception):
    """The user can correct this without exposing data in the Fusion console."""


@dataclass(frozen=True)
class Binding:
    product: str
    slot: str | None
    holder: str | None
    definition: str


@dataclass(frozen=True)
class Source:
    machine: str | None
    tools: tuple[Binding, ...]


def identifier(value: object) -> str:
    if not isinstance(value, str) or not ID.fullmatch(value):
        raise SyncError("Expected an exact Shop ID.")
    return value


def load_source(root: Path) -> Source:
    """Only local, single-tool exports next to the binding file are accepted."""
    config = json.loads((root / "bindings.json").read_text(encoding="utf-8"))
    if not isinstance(config, dict) or config.keys() - {"machine", "tools"}:
        raise SyncError("Check the keys in bindings.json.")
    machine = identifier(config["machine"]) if "machine" in config else None
    tools = config.get("tools")
    if not isinstance(tools, list) or not tools:
        raise SyncError("Map at least one reviewed tool in bindings.json.")
    seen: set[str] = set()
    bindings: list[Binding] = []
    for entry in tools:
        if not isinstance(entry, dict) or entry.keys() - {
            "product",
            "export",
            "holder",
            "slot",
            "sha256",
        }:
            raise SyncError("Unknown tool binding fields.")
        product = identifier(entry.get("product"))
        slot = entry.get("slot")
        holder = entry.get("holder")
        if machine:
            if not isinstance(slot, str) or not re.fullmatch(r"T[1-9][0-9]{0,9}", slot):
                raise SyncError("Bind each machine tool to a number such as T4.")
            holder = identifier(holder)
        elif slot is not None or holder is not None:
            raise SyncError("Set a machine before mapping assemblies.")
        key = slot or product
        if key in seen:
            raise SyncError("Duplicate tool binding.")
        seen.add(key)
        name = identifier(entry.get("export"))
        path = root / (name + ".json")
        if (
            path.is_symlink()
            or not path.is_file()
            or path.stat().st_size > 4 * 1024 * 1024
        ):
            raise SyncError("Expected a regular local Fusion export.")
        content = path.read_bytes()
        definition = content.decode("utf-8")
        # T4 can be reassigned to a completely different assembly. Only
        # publish the exact bytes the operator reviewed for this binding.
        if machine or "sha256" in entry:
            if entry.get("sha256") != hashlib.sha256(content).hexdigest():
                raise SyncError("Recheck the reviewed export and its sha256.")
        if machine:
            try:
                assembly = Assembly.read(definition)
            except (KeyError, TypeError, ValueError, AttributeError) as exc:
                raise SyncError("Expected one reviewed Fusion assembly.") from exc
            if not assembly.holder or assembly.holder.kind != "holder":
                raise SyncError("The reviewed machine export needs a holder.")
        bindings.append(Binding(product, slot, holder, definition))
    return Source(machine, tuple(bindings))


def cli_executable() -> str:
    executable = shutil.which("ha-shop")
    if executable is None:
        for prefix in (Path.home() / ".nix-profile", Path("/run/current-system/sw")):
            candidate = prefix / "bin" / "ha-shop"
            if candidate.is_file():
                executable = str(candidate)
                break
    if not executable:
        raise SyncError("Install the ha-shop CLI.")
    return executable


def inventory(machine: str | None) -> dict:
    executable = cli_executable()
    arguments = ["tools", identifier(machine)] if machine else ["list"]
    result = subprocess.run(
        [executable, "--transport", "home-assistant", "--json", *arguments],
        capture_output=True,
        timeout=20,
        check=False,
    )
    if result.returncode:
        raise SyncError("Check the ha-shop CLI connection to Home Assistant.")
    decoded = json.loads(result.stdout)
    if not isinstance(decoded, dict):
        raise SyncError("Unrecognized Shop response.")
    return decoded


def select(source: Source, data: dict) -> list[Binding]:
    machine = source.machine
    if machine:
        report = data.get("machine")
        if (
            data["status"] != "current"
            or not report
            or report["id"] != machine
            or not report["available"]
            or not report["table_complete"]
            or report["tools"] is None
            or data["needs_review"]
        ):
            raise SyncError("Check machine availability, table and pairings in Shop.")
        reported = {row["slot"] for row in report["tools"]}
        items = data["paired"]
    else:
        reported = set()
        items = data["items"]

    free: set[str] = set()
    cutters: dict[str, str] = {}
    holders: dict[str, str] = {}
    for item in items:
        stock = item["stock"]
        product = item["product"]
        kind = product["kind"]
        if (
            stock["retired"]
            or product["geometry"]["verified"] is not True
            or kind not in CUTTERS | HOLDERS
        ):
            continue
        identity = identifier(product["id"])
        if not machine:
            if kind in CUTTERS and not stock["needs_count"] and stock["available"] > 0:
                free.add(identity)
            continue
        by_slot = holders if kind in HOLDERS else cutters
        for mount in item["mounts"]:
            if mount["machine_id"] == machine and mount["slot"] in reported:
                slot = mount["slot"]
                if slot in by_slot:
                    raise SyncError("Ambiguous tool pairing.")
                by_slot[slot] = identity

    return [
        binding
        for binding in source.tools
        if (binding.slot is None and binding.product in free)
        or (
            binding.slot is not None
            and cutters.get(binding.slot) == binding.product
            and holders.get(binding.slot) == binding.holder
        )
    ]


def digest(data: str) -> str:
    encoded = json.dumps(json.loads(data), sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(encoded.encode()).hexdigest()


class Asset(Protocol):
    def toString(self) -> str: ...


class Library(Protocol):
    @property
    def count(self) -> int: ...
    def toJson(self) -> str: ...


class Libraries(Protocol):
    def childAssetURLs(self, parent: Asset) -> list[Asset]: ...
    def toolLibraryAtURL(self, url: Asset) -> Library: ...
    def importToolLibrary(self, lib: Library, parent: Asset, name: str) -> Asset: ...
    def updateToolLibrary(self, url: Asset, lib: Library) -> bool: ...


def publish(
    root: Path,
    libraries: Libraries,
    local: Asset,
    library: Library,
    machine: str | None,
) -> str:
    """Only update the exact local asset created by this add-in, never by name."""
    scope = "machine-" + machine if machine else "stock"
    state = root / ("managed-" + scope + ".json")
    signature = digest(library.toJson())
    if state.exists():
        last = json.loads(state.read_text(encoding="utf-8"))
        target = next(
            (
                url
                for url in libraries.childAssetURLs(local)
                if url.toString() == last["url"]
            ),
            None,
        )
        if target is None:
            raise SyncError("The managed local library moved or no longer exists.")
        current = digest(libraries.toolLibraryAtURL(target).toJson())
        if current != last["saved"]:
            raise SyncError("Managed library changed in Fusion. No edits were made.")
        if last["requested"] == signature:
            return "Already current"
        if not libraries.updateToolLibrary(target, library):
            raise SyncError("Fusion did not update the managed library.")
    else:
        if not library.count:
            return "No matching verified tools"
        target = libraries.importToolLibrary(library, local, "Shop - " + scope)
        if not target:
            raise SyncError("Fusion did not import the library.")
    saved = libraries.toolLibraryAtURL(target)
    if not saved or saved.count != library.count:
        raise SyncError("Verify the resulting library in Fusion.")
    receipt = {
        "url": target.toString(),
        "requested": signature,
        "saved": digest(saved.toJson()),
    }
    with tempfile.NamedTemporaryFile(dir=root, mode="w", delete=False) as output:
        json.dump(receipt, output)
    os.replace(output.name, state)
    return "Updated"
