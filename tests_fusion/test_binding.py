"""Reusing T4 does not make a replacement export the approved assembly."""

import hashlib
import json
from pathlib import Path

import pytest

from fusion.ShopSync.sync import SyncError, load_source


def export(diameter: float = 6.0, holder: str = "H1") -> bytes:
    tool = {
        "type": "flat end mill",
        "unit": "millimeters",
        "geometry": {"DC": diameter},
        "post-process": {"number": 4},
    }
    if holder:
        tool["holder"] = {"type": "holder", "product-id": holder}
    return json.dumps({"data": [tool]}).encode()


def bind(root: Path, data: bytes, *, pin: bool = True) -> None:
    row = {"product": "bit", "holder": "chuck", "slot": "T4", "export": "approved"}
    if pin:
        row["sha256"] = hashlib.sha256(data).hexdigest()
    (root / "bindings.json").write_text(json.dumps({"machine": "mill", "tools": [row]}))
    (root / "approved.json").write_bytes(data)


def test_legacy_machine_file_cannot_silently_change(tmp_path: Path) -> None:
    bind(tmp_path, export(), pin=False)
    (tmp_path / "approved.json").write_bytes(export(6.35, "H2"))
    with pytest.raises(SyncError, match="sha256"):
        load_source(tmp_path)


def test_machine_export_requires_both_approval_and_holder(tmp_path: Path) -> None:
    bind(tmp_path, export())
    assert load_source(tmp_path).tools[0].slot == "T4"
    for other in (export(6.35), export(holder="H2"), export(holder="")):
        (tmp_path / "approved.json").write_bytes(other)
        with pytest.raises(SyncError, match="review"):
            load_source(tmp_path)
    bind(tmp_path, export(holder=""))
    with pytest.raises(SyncError, match="holder"):
        load_source(tmp_path)
