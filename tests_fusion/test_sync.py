"""Fusion is not present on CI. Exercise the local-only library boundary."""

import hashlib
import json
import sys
from dataclasses import dataclass
from importlib import import_module
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch

import pytest

from fusion.ShopSync.sync import (
    Asset,
    Binding,
    Library,
    Source,
    SyncError,
    inventory,
    load_source,
    publish,
    select,
)


def item(
    product: str,
    kind: str = "drill",
    *,
    available: int = 1,
    counted: bool = True,
    verified: bool = True,
    retired: bool = False,
    machine: str | None = None,
) -> dict:
    return {
        "product": {"id": product, "kind": kind, "geometry": {"verified": verified}},
        "stock": {
            "available": available,
            "needs_count": not counted,
            "retired": retired,
        },
        "mounts": [{"machine_id": machine, "slot": "T4"}] if machine else [],
    }


def binding(name: str) -> Binding:
    return Binding(name, None, None, "{}")


def test_stock_requires_reviewed_cutters_and_deduplicates_bins() -> None:
    rows = [
        item("ok"),
        item("ok"),
        item("gone", available=0),
        item("pending", counted=False),
        item("no-spec", verified=False),
        item("fixture", "vise"),
        item("old", retired=True),
    ]
    source = Source(
        None,
        tuple(
            binding(name)
            for name in (
                "ok",
                "gone",
                "pending",
                "no-spec",
                "fixture",
                "old",
                "missing",
            )
        ),
    )
    assert select(source, {"items": rows}) == [binding("ok")]


def test_machine_requires_current_number_cutter_and_holder() -> None:
    tool = Binding("bit", "T4", "chuck", "{}")
    source = Source("mill", (tool,))
    drill = item("bit", machine="mill", available=0)
    holder = item("chuck", "holder", machine="mill", available=0)
    machine = {
        "id": "mill",
        "available": True,
        "table_complete": True,
        "tools": [{"slot": "T4"}],
    }
    data = {
        "status": "current",
        "needs_review": [],
        "machine": machine,
        "paired": [drill, holder],
    }
    assert select(source, data) == [tool]
    # A confirmed machine assembly is independent of uncounted spares.
    drill["stock"]["needs_count"] = holder["stock"]["needs_count"] = True
    assert select(source, data) == [tool]
    assert (
        select(
            source,
            {**data, "paired": [item("bit", machine="mill", verified=False), holder]},
        )
        == []
    )
    for changed in [
        dict(status="unavailable"),
        dict(needs_review=["T4"]),
        dict(machine=dict(machine, table_complete=False)),
        dict(machine=dict(machine, available=False)),
    ]:
        with pytest.raises(SyncError):
            select(source, {**data, **changed})
    assert select(source, {**data, "paired": [holder]}) == []
    assert (
        select(
            source,
            {**data, "paired": [drill, item("chuck", "holder", machine="other")]},
        )
        == []
    )
    assert (
        select(
            source, {**data, "paired": [drill, item("new", "holder", machine="mill")]}
        )
        == []
    )


def test_private_bindings_and_cli_transport(tmp_path: Path) -> None:
    mapping = {"product": "bit", "export": "approved"}
    config = tmp_path / "bindings.json"
    config.write_text(json.dumps({"tools": [mapping]}))
    (tmp_path / "approved.json").write_text("{}")
    assert load_source(tmp_path) == Source(None, (binding("bit"),))
    for invalid in [[mapping, mapping], [dict(mapping, export="../other")]]:
        config.write_text(json.dumps({"tools": invalid}))
        with pytest.raises(SyncError):
            load_source(tmp_path)
    with (
        patch("shutil.which", return_value="/bin/ha-shop"),
        patch("subprocess.run") as run,
    ):
        run.return_value.returncode = 0
        run.return_value.stdout = b'{"paired":[]}'
        assert inventory("mill") == {"paired": []}
        assert run.call_args.args[0] == [
            "/bin/ha-shop",
            "--transport",
            "home-assistant",
            "--json",
            "tools",
            "mill",
        ]
        run.return_value.returncode = 1
        with pytest.raises(SyncError):
            inventory(None)


@dataclass
class Url:
    name: str

    def toString(self) -> str:
        return self.name


@dataclass
class Tools:
    parts: list[str]

    @property
    def count(self) -> int:
        return len(self.parts)

    def toJson(self) -> str:
        return json.dumps(self.parts)


class Local:
    def __init__(self) -> None:
        self.saved: Library = Tools([])
        self.writes = 0

    def childAssetURLs(self, parent: Asset) -> list[Asset]:
        return [Url("local/other"), Url("local/managed")]

    def toolLibraryAtURL(self, url: Asset) -> Library:
        assert url.toString() == "local/managed"
        return self.saved

    def importToolLibrary(self, lib: Library, parent: Asset, name: str) -> Asset:
        assert name == "Shop - stock" and parent.toString() == "local/"
        self.saved = lib
        self.writes += 1
        return Url("local/managed")

    def updateToolLibrary(self, url: Asset, lib: Library) -> bool:
        assert url.toString() == "local/managed"
        self.writes += 1
        self.saved = lib
        return True


def test_only_owned_library_is_reconciled_and_user_edits_are_preserved(
    tmp_path: Path,
) -> None:
    libs = Local()
    local = Url("local/")
    initial = Tools(["a", "b"])
    assert publish(tmp_path, libs, local, initial, None) == "Updated"
    assert publish(tmp_path, libs, local, initial, None) == "Already current"
    assert libs.writes == 1
    assert publish(tmp_path, libs, local, Tools(["a"]), None) == "Updated"
    assert libs.saved.count == 1 and libs.writes == 2
    libs.saved = Tools(["personal"])
    with pytest.raises(SyncError, match="changed in Fusion"):
        publish(tmp_path, libs, local, initial, None)
    assert libs.writes == 2
    with (
        patch.object(libs, "childAssetURLs", return_value=[]),
        pytest.raises(SyncError, match="moved"),
    ):
        publish(tmp_path, libs, local, initial, None)
    assert libs.writes == 2


def test_fusion_command_checks_number_before_importing_and_handles_breakage(
    tmp_path: Path,
) -> None:
    directory = tmp_path / ".config/ha-shop/fusion"
    directory.mkdir(parents=True)
    definition = json.dumps(
        {
            "data": [
                {
                    "type": "drill",
                    "holder": {"type": "holder", "product-id": "H"},
                    "post-process": {"number": 4},
                }
            ]
        }
    )
    (directory / "bindings.json").write_text(
        json.dumps(
            {
                "machine": "mill",
                "tools": [
                    {
                        "product": "bit",
                        "holder": "chuck",
                        "slot": "T4",
                        "export": "approved",
                        "sha256": hashlib.sha256(definition.encode()).hexdigest(),
                    }
                ],
            }
        )
    )
    (directory / "approved.json").write_bytes(definition.encode())
    rows = {
        "status": "current",
        "machine": {
            "id": "mill",
            "tools": [{"slot": "T4"}],
            "available": True,
            "table_complete": True,
        },
        "needs_review": [],
        "paired": [
            item("bit", machine="mill"),
            item("chuck", "holder", machine="mill"),
        ],
    }
    cam = MagicMock()
    core = SimpleNamespace(
        CommandEventHandler=object, CommandCreatedEventHandler=object
    )
    runtime = SimpleNamespace(cam=cam, core=core)
    origin = cam.ToolLibrary.createFromJson.return_value
    origin.count = 1
    tool = origin.item.return_value
    number = tool.parameters.itemByName.return_value.value
    number.value = 5
    result = cam.ToolLibrary.createEmpty.return_value
    result.count = 1
    result.toJson.return_value = '["bit"]'
    libs = cam.CAMManager.get.return_value.libraryManager.toolLibraries
    libs.urlByLocation.return_value = Url("local/")
    managed = Url("local/managed")
    libs.importToolLibrary.return_value = managed
    libs.toolLibraryAtURL.return_value = Tools(["bit"])
    libs.childAssetURLs.return_value = [Url("local/other"), managed]
    with (
        patch.dict(sys.modules, {"adsk": runtime, "adsk.cam": cam, "adsk.core": core}),
        patch.object(Path, "home", return_value=tmp_path),
    ):
        addin = import_module("fusion.ShopSync.ShopSync")
        with patch.object(addin, "inventory", return_value=rows):
            with pytest.raises(SyncError, match="number differs"):
                addin.sync()
            libs.importToolLibrary.assert_not_called()
            result.add.assert_not_called()
            number.value = 4
            assert addin.sync() == "Updated. 1 of 1 bindings available."
            result.add.assert_called_once_with(tool)
            libs.importToolLibrary.assert_called_once_with(
                result, Url("local/"), "Shop - machine-mill"
            )
            assert addin.sync() == "Already current. 1 of 1 bindings available."
            libs.updateToolLibrary.assert_not_called()
            # A broken cutter leaves the holder in T4. Nothing remains eligible.
            rows["paired"] = [item("chuck", "holder", machine="mill")]
            result.count = 0
            result.toJson.return_value = "[]"
            libs.toolLibraryAtURL.side_effect = [Tools(["bit"]), Tools([])]
            assert addin.sync() == "Updated. 0 of 1 bindings available."
            libs.updateToolLibrary.assert_called_once_with(managed, result)
