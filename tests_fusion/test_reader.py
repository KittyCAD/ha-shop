"""Saved-only desktop access, not a simulated post or generated toolpath."""

import json
from collections.abc import Iterator
from pathlib import Path
from types import SimpleNamespace as Obj
from unittest.mock import Mock, patch

import pytest

from fusion.ShopSync.components import Assembly
from fusion.ShopSync.reader import Scan, Skipped, read_saved
from fusion.ShopSync.transfer import destination, export, upload


def tool(number: int = 7, holder: str | None = "Chuck", gauge: float = 3) -> str:
    raw = {
        "type": "drill",
        "vendor": "Sample",
        "product-id": "D-1",
        "guid": "sample-guid",
        "unit": "inches",
        "geometry": {
            "DC": 0.125,
            "LB": gauge - 1,
            "SFDM": 0.25,
            "OAL": 2,
            "NOF": 2,
            "assemblyGaugeLength": gauge,
        },
        "post-process": {"number": number, "length-offset": 4, "diameter-offset": 14},
    }
    if holder:
        raw["holder"] = {
            "type": "holder",
            "product-id": holder,
            "unit": "millimeters",
            "gaugeLength": 50,
            "segments": [{"lower-diameter": 25}],
        }
    return json.dumps(raw)


def test_cutter_identity_survives_a_holder_offset_and_projection_change() -> None:
    a = Assembly.read(tool())
    b = Assembly.read(tool(10, "Alternate", 4))
    assert a.cutter == b.cutter
    assert a.holder != b.holder
    assert a.number == 7 and b.number == 10
    assert a.cutter.diameter_mm == 3.175
    assert a.cutter.shank_mm == 6.35
    assert a.assembly_gauge_mm == 76.2
    assert a.holder and a.holder.length_mm == 50
    assert Assembly.read(tool(holder=None)).holder is None
    assert Assembly.read(json.dumps({"data": [json.loads(tool())]})) == a
    raw = json.loads(tool())
    with pytest.raises(ValueError):
        Assembly.read(json.dumps({"data": [raw, raw]}))
    raw["product-id"] = "A" * 257
    unknown = Assembly.read(json.dumps(raw))
    assert unknown.cutter.part_number is None
    assert unknown.cutter != a.cutter


class Documents(list[Obj]):
    def __init__(self, hidden: Obj) -> None:
        super().__init__()
        self.hidden = hidden
        self.opened = 0

    def open(self, source: Obj, visible: bool) -> Obj:
        assert not visible and self.hidden.dataFile is source
        self.opened += 1
        return self.hidden


class Products(list[Obj]):
    def __init__(self, cam: Obj | None) -> None:
        super().__init__([Obj(productType="DesignProductType")])
        self.cam = cam

    def itemByProductType(self, product: str) -> Obj:
        assert product == "CAMProductType"
        if self.cam is None:
            raise RuntimeError("3 : failed to find product")
        return self.cam


class Setups:
    def __init__(self, items: list[Obj]) -> None:
        self.items = items
        self.count = len(items)

    def __iter__(self) -> Iterator[Obj]:
        return iter(self.items)


def desktop() -> tuple[Obj, Obj, Obj]:
    hub = Obj(name="Example workshop", id="example-hub")
    project = Obj(name="Demo", id="project", parentHub=hub)
    hub.dataProjects = [project]
    folder = Obj(isRoot=True, dataFolders=[], dataFiles=[])
    project.rootFolder = folder
    nested = Obj(isRoot=False, name="Saved work", parentFolder=folder, dataFolders=[])
    folder.dataFolders = [nested]
    source = Obj(
        id="demo:design",
        name="Plate",
        versionId="one",
        fileExtension="f3d",
        parentProject=project,
        parentFolder=nested,
        versionNumber=1,
        latestVersionNumber=1,
        isComplete=True,
        isInUse=False,
        hasOutofDateChildReferences=False,
        fusionWebURL="https://example.autodesk360.com/g/design",
    )
    nested.dataFiles = [source, source, Obj(fileExtension="pdf")]
    parameters = Obj(
        itemByName=lambda key: Obj(
            value=Obj(
                value={
                    "tool_number": 7,
                    "tool_spindleSpeed": 1600,
                    "tool_feedCutting": 200,
                }.get(key)
            )
        )
    )
    op = Obj(
        operationId=22,
        name="Drill",
        strategy="drill",
        tool=Obj(parameters=parameters, toJson=tool),
        toolPreset=Obj(name="General"),
        parameters=parameters,
        hasToolpath=True,
        isToolpathValid=False,
        isSuppressed=False,
        isGenerating=False,
        hasWarning=True,
        hasError=False,
    )
    setup = Obj(
        operationId=1,
        name="First",
        operationType=0,
        machine=Obj(model="Sample"),
        stockMode=1,
        stockMaterial=Obj(name="Aluminum"),
        fixtures=[Obj(name="Jaws")],
        workCoordinateSystem=Obj(asArray=lambda: list(range(16))),
        allOperations=[op, Obj(**(vars(op) | {"operationId": 23}))],
    )
    nc = Obj(
        operationId=5,
        name="Combined",
        postConfiguration=Obj(description="Example"),
        filteredOperations=[setup.allOperations[1], op, op],
    )
    doc = Obj(
        dataFile=source,
        isModified=False,
        isVisible=False,
        products=Products(Obj(setups=Setups([setup]), ncPrograms=[nc])),
        close=Mock(return_value=True),
    )
    app = Obj(data=Obj(activeHub=hub), isOffLine=False, documents=Documents(doc))
    return app, doc, source


def test_hidden_design_is_closed_and_no_program_is_posted(tmp_path: Path) -> None:
    app, doc, source = desktop()
    file = tmp_path / "scan.jsonl"
    cache = tmp_path / "cache.json"
    first = Scan("example-hub")
    list(export(app, first, file, cache))
    assert first.designs == 1 and first.documents == 1 and first.operations == 2
    assert not first.issues
    doc.close.assert_called_once_with(False)
    data = json.loads(file.read_bytes())
    assert data["programs"][0]["operations"] == [23, 22, 22]
    assert data["folders"] == ["Saved work"]
    assert data["web_url"] == source.fusionWebURL
    assert len(data["components"]) == 2
    op = data["setups"][0]["operations"][0]
    assert op["has_toolpath"] and not op["valid"]
    assert (op["cutter"], op["holder"], op["number"], op["diameter_offset"]) == (
        0,
        1,
        7,
        14,
    )
    assert op["spindle_rpm"] == 1600 and op["feed_mm_min"] == 200
    second = Scan("example-hub")
    list(export(app, second, file, cache))
    assert second.reused == 1 and json.loads(file.read_bytes()) == data
    assert app.documents.opened == 1
    source.isComplete = False
    interrupted = Scan("example-hub")
    list(export(app, interrupted, file, cache))
    assert interrupted.documents == 0 and interrupted.issues
    assert json.loads(file.read_bytes()) == data
    source.isComplete = True
    source.versionId = "two"
    source.versionNumber = source.latestVersionNumber = 2
    doc.products = Products(None)
    list(export(app, Scan("example-hub"), file, cache))
    assert app.documents.opened == 2
    empty = json.loads(file.read_bytes())
    assert empty["version"] == 2 and empty["setups"] == [] and empty["components"] == []


def test_scan_rechecks_scope_and_never_closes_a_users_work(tmp_path: Path) -> None:
    app, doc, source = desktop()
    doc.isVisible = True
    app.documents.append(doc)
    assert read_saved(app, source)
    doc.isModified = True
    with pytest.raises(Skipped):
        read_saved(app, source)
    doc.close.assert_not_called()
    assert not app.documents.opened
    source.isComplete = False
    with pytest.raises(Skipped):
        read_saved(app, source)
    app, doc, source = desktop()
    doc.isVisible = True
    with pytest.raises(Skipped):
        read_saved(app, source)
    doc.close.assert_not_called()
    app, doc, source = desktop()
    target = tmp_path / "out.jsonl"
    target.write_text("original")
    iterator = export(app, Scan("example-hub"), target, tmp_path / "cache")
    next(iterator)
    app.data.activeHub.id = "other"
    with pytest.raises(Skipped):
        next(iterator)
    assert target.read_text() == "original"
    assert list(tmp_path.iterdir()) == [target]


def test_canceled_deleted_and_non_cam_designs_are_never_sent(tmp_path: Path) -> None:
    app, doc, source = desktop()
    doc.products = Products(None)
    scan = Scan("example-hub")
    assert not any(scan.collect(app)) and not scan.issues
    cache = {
        source.id: {"version": "one", "document": {"name": "no longer accessible"}}
    }
    app.data.activeHub.dataProjects = []
    assert not any(Scan("example-hub").collect(app, cache))
    assert cache == {}
    app, doc, source = desktop()
    target = tmp_path / "result.jsonl"
    iterator = export(app, Scan("example-hub"), target, tmp_path / "cache")
    next(iterator)
    iterator.close()
    assert not list(tmp_path.iterdir())


def test_upload_only_uses_configured_cli_and_intended_destination(
    tmp_path: Path,
) -> None:
    env = {
        "HOME_ASSISTANT_URL": "https://example.org",
        "HOME_ASSISTANT_TOKEN_FILE": "example-private-file",
    }
    with (
        patch.dict("os.environ", env, clear=True),
        patch("shutil.which", return_value="/bin/ha-shop"),
        patch("subprocess.run") as run,
    ):
        file = tmp_path / "scan.jsonl"
        assert destination() == "example.org"
        assert not upload(file, "different.example.org")
        run.assert_not_called()
        run.return_value.returncode = 0
        assert upload(file, "example.org")
        assert run.call_args.args[0] == [
            "/bin/ha-shop",
            "--transport",
            "home-assistant",
            "fusion",
            "import",
            "--input",
            str(file),
        ]
        run.return_value.returncode = 1
        assert not upload(file, "example.org")
    with patch.dict("os.environ", {}, clear=True):
        assert destination() is None
