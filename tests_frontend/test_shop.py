"""Run the released UI on regular Google Chrome and a real, temporary service."""

import asyncio
import hashlib
import json
import os
from collections.abc import AsyncGenerator, AsyncIterator
from contextlib import asynccontextmanager
from datetime import UTC, datetime
from pathlib import Path
from typing import Literal

import aiohttp
import pytest
from aiohttp import web
from aiohttp.test_utils import TestServer
from playwright.async_api import Locator, Page, Route, async_playwright, expect

pytestmark = [
    pytest.mark.usefixtures("socket_enabled"),
    pytest.mark.skipif(
        os.getenv("GITHUB_ACTIONS") != "true",
        reason="Browser release checks use Google Chrome on the hosted runner.",
    ),
]
TOKEN = "fictional-inventory-operator-fixture-only"


@pytest.fixture
def reported_types() -> dict[int, str]:
    return {}


@pytest.fixture
async def collector(reported_types: dict[int, str]) -> AsyncIterator[str]:
    async def read(request: web.Request) -> web.Response:
        assert (
            request.path == "/v1/telemetry" and "Authorization" not in request.headers
        )
        return web.json_response(
            {
                "version": "0.3.0",
                "machines": [
                    {
                        "id": "mill",
                        "name": "Mill 01",
                        "available": True,
                        "last_seen": datetime.now(UTC).isoformat(),
                        "model": "VMC",
                        "tools": {
                            "table_kind": "mill",
                            "station_count": 24,
                            "raw_slot_count": 24,
                            "unassigned_tool_count": 20,
                            "tools": [
                                {
                                    "tool_id": str(number),
                                    "pocket": pocket,
                                    "state": "in_pocket" if pocket else "active",
                                    "tool_type": reported_types.get(number, kind),
                                }
                                for number, pocket, kind in [
                                    (4, 0, "Drill"),
                                    (5, 7, "End mill"),
                                    (12, 1, None),
                                    (17, 6, "Spot drill"),
                                ]
                            ],
                        },
                    },
                    {
                        "id": "lathe",
                        "name": "Lathe 02",
                        "available": False,
                        "model": "Lathe",
                    },
                ],
            }
        )

    app = web.Application()
    app.router.add_get("/v1/telemetry", read)
    async with TestServer(app) as server:
        yield str(server.make_url("/"))


@pytest.fixture
def receipt_quantity() -> int | None:
    return 5


@pytest.fixture
async def service(
    tmp_path: Path, unused_tcp_port: int, collector: str, receipt_quantity: int | None
) -> AsyncIterator[str]:
    origin = f"http://127.0.0.1:{unused_tcp_port}"
    child = await asyncio.create_subprocess_exec(
        "target/debug/shop-server",
        "--bind",
        f"127.0.0.1:{unused_tcp_port}",
        "--database",
        str(tmp_path / "shop.db"),
        env={"SHOP_TOKEN": TOKEN, "SHOP_HAAS_URL": collector},
    )
    try:
        async with aiohttp.ClientSession(
            base_url=origin, headers={"Authorization": f"Bearer {TOKEN}"}
        ) as session:
            async with asyncio.timeout(12):
                while True:
                    try:
                        async with session.get("/health") as response:
                            assert response.status == 200
                            machines = await (await session.get("/v1/machines")).json()
                            if machines["machines"]:
                                break
                            await asyncio.sleep(0.05)
                    except aiohttp.ClientError:
                        assert child.returncode is None
                        await asyncio.sleep(0.05)
            for key, kind, name, brand, number, location, qty in [
                (
                    "bit",
                    "drill",
                    "Carbide drill, 6 mm",
                    "Example Tools",
                    "DR-06",
                    "Drawer A2",
                    4,
                ),
                ("taper", "holder", "ER32 collet chuck", "Acme", "H-120", "Rack B", 1),
                (
                    "vise",
                    "vise",
                    "Low-profile 77 mm vise",
                    "Example Workholding",
                    "V-77",
                    "Cart 2",
                    1,
                ),
                (
                    "cut",
                    "end_mill",
                    "Square end mill, extra-long reach, four flutes",
                    "Acme",
                    "EM-16",
                    "Drawer B4",
                    3,
                ),
            ]:
                item = {
                    "id": key,
                    "product": {
                        "id": key,
                        "kind": kind,
                        "name": name,
                        "manufacturer": brand,
                        "part_number": number,
                    },
                    "details": {
                        "location": location,
                        "minimum": 2 if key == "vise" else 1,
                    },
                    "quantity": qty,
                }
                async with session.post(
                    "/v1/inventory", json=item, headers={"Idempotency-Key": key}
                ) as response:
                    assert response.status == 200, await response.text()
            for key, action in [
                (
                    "taper",
                    {
                        "action": "install",
                        "mount": {"machine_id": "mill", "slot": "T04"},
                    },
                ),
                ("cut", {"action": "break"}),
                (
                    "cut",
                    {
                        "action": "install",
                        "mount": {"machine_id": "mill", "slot": "T5"},
                    },
                ),
            ]:
                async with session.get(f"/v1/inventory/{key}") as current:
                    etag = current.headers["ETag"]
                async with session.post(
                    f"/v1/inventory/{key}/events",
                    headers={
                        "Idempotency-Key": f"act-{key}-{action['action']}",
                        "If-Match": etag,
                    },
                    json={"change": action},
                ) as response:
                    assert response.status == 200, await response.text()
            batch = {
                "lines": [
                    {
                        "source_key": "a" * 64,
                        "name": "Spot drill, 3 mm",
                        "kind": "spot_drill",
                        "quantity": receipt_quantity,
                    }
                ]
            }
            async with session.post("/v1/imports/preview", json=batch) as response:
                digest = (await response.json())["review"]
            async with session.post(
                "/v1/imports",
                json={"batch": batch, "review": digest},
                headers={"Idempotency-Key": "candidate"},
            ) as response:
                assert response.status == 200
        yield origin
    finally:
        if child.returncode is None:
            child.terminate()
        await child.wait()


@pytest.fixture
async def page(service: str) -> AsyncIterator[Page]:
    async with async_playwright() as playwright:
        browser = await playwright.chromium.launch(channel="chrome")
        page = await browser.new_page()
        errors = []
        page.on("pageerror", lambda err: errors.append(str(err)))
        page.set_default_timeout(6500)
        try:
            await page.goto(service)
            await page.get_by_label("API credential").fill(TOKEN)
            await page.get_by_role("button", name="Connect").click()
            await expect(page.get_by_role("link", name="Carbide drill")).to_be_visible()
            yield page
            assert not errors
        finally:
            await browser.close()


@pytest.mark.parametrize("width", [320, 390, 1280])
@pytest.mark.parametrize("theme", ["light", "dark"])
async def test_layout_and_keyboard(
    page: Page, width: int, theme: Literal["light", "dark"]
) -> None:
    await page.set_viewport_size({"width": width, "height": 844})
    await page.emulate_media(color_scheme=theme)
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    path = folder / f"{width}-{theme}"
    await page.screenshot(
        path=f"{path}-list.png", animations="disabled", full_page=True
    )
    assert await page.locator("ha-shop-panel").evaluate(
        "el => el.scrollWidth <= el.clientWidth"
    )
    for selector in ("header", ".kit-filter-toolbar", ".equipment-card"):
        assert await page.locator(selector).evaluate_all(
            "nodes => nodes.every(el => el.scrollWidth <= el.clientWidth + 1)"
        )
    row = page.get_by_role("link", name="Carbide drill")
    await row.focus()
    await row.press("Enter")
    dialog = page.get_by_role("dialog")
    await expect(dialog.get_by_role("heading", name="History")).to_be_visible()
    await expect(dialog.get_by_text("Added to inventory")).to_be_visible()
    await page.screenshot(path=f"{path}-detail.png", animations="disabled")
    await dialog.get_by_role("button", name="Report broken").click()
    await expect(dialog.get_by_role("button", name="Mark broken")).to_be_visible()
    assert await dialog.evaluate("el => el.scrollWidth <= el.clientWidth")
    await page.screenshot(path=f"{path}-broken.png", animations="disabled")
    await page.keyboard.press("Escape")
    await expect(dialog).to_be_hidden()
    await expect(row).to_be_focused()
    await page.go_forward()
    await expect(dialog).to_be_visible()
    await page.go_back()
    await expect(dialog).to_be_hidden()


@pytest.mark.parametrize("receipt_quantity", [None])
async def test_search_break_undo_and_count(page: Page) -> None:
    await page.get_by_role("searchbox").fill("dr-06")
    await page.get_by_role("link", name="Carbide drill").click()
    await page.get_by_role("button", name="Report broken").click()
    await page.get_by_label("Note (optional)").fill("Chipped tip")
    await page.get_by_role("button", name="Mark broken").click()
    row = page.get_by_role("link", name="Carbide drill")
    await expect(row).to_contain_text("1 broken")
    await row.click()
    await expect(page.get_by_text("Chipped tip")).to_be_visible()
    await page.get_by_role("button", name="Undo last change").click()
    await page.get_by_role("button", name="Undo", exact=True).click()
    await expect(row).not_to_contain_text("1 broken")
    await page.get_by_role("searchbox").clear()
    if not await page.locator("#equipment-filters").evaluate("el=>el.open"):
        await page.get_by_text("Filters", exact=True).click()
    await page.get_by_role("combobox", name="Status").select_option("count")
    await page.get_by_role("link", name="Spot drill").click()
    await page.get_by_role("button", name="Confirm count").click()
    await page.get_by_label("Usable spares counted").fill("3")
    await page.get_by_role("button", name="Save count").click()
    await expect(page.get_by_text("No matching items")).to_be_visible()
    await page.get_by_role("button", name="Clear filters").first.click()
    await expect(page.locator('[data-item^="ramp-"] .free strong')).to_have_text("3")


async def test_search_preserves_unchanged_tool_previews(page: Page) -> None:
    row = page.locator('[data-item="bit"]')
    preview = await row.locator(".kit-preview svg").element_handle()
    assert preview is not None
    await page.get_by_role("searchbox").fill("dr-06")
    await expect(page.locator("[data-item]")).to_have_count(1)
    assert await preview.evaluate("svg => svg.isConnected")
    await page.get_by_role("searchbox").clear()
    await expect(page.locator('[data-item="taper"]')).to_be_visible()
    assert await preview.evaluate("svg => svg.isConnected")


async def test_manual_entry_deep_link_and_session_isolation(page: Page) -> None:
    await page.get_by_role("button", name="Add item").click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_label("Name", exact=True).fill("Sample drill <b>titanium</b>")
    assert await dialog.locator('option[value="machine"]').count() == 0
    await dialog.get_by_label("Type").select_option("drill")
    await dialog.get_by_label("Inventory ID").fill("sample-01")
    await dialog.get_by_role("button", name="Add item").click()
    row = page.locator('[data-item="sample-01"]')
    await expect(row).to_contain_text("<b>titanium</b>")
    await row.click()
    assert page.url.endswith("#/item/sample-01")
    await page.reload()
    await expect(page.get_by_role("button", name="Connect")).to_be_visible()
    await page.get_by_label("API credential").fill(TOKEN)
    await page.get_by_role("button", name="Connect").click()
    await expect(dialog).to_be_visible()
    await dialog.get_by_role("button", name="Close").click()
    await page.get_by_role("button", name="Sign out").click()
    await expect(row).to_have_count(0)


@pytest.mark.parametrize(
    "width,height,from_bin",
    [
        (320, 720, True),
        (390, 844, True),
        (390, 844, False),
        (844, 390, True),
        (1280, 900, True),
    ],
)
@pytest.mark.parametrize("theme", ["light", "dark"])
async def test_live_slot_pairing_and_break(
    page: Page, width: int, height: int, from_bin: bool, theme: Literal["light", "dark"]
) -> None:
    await page.set_viewport_size({"width": width, "height": height})
    await page.emulate_media(color_scheme=theme)
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    suffix = "" if from_bin else "-found"
    path = folder / f"{width}-{theme}{suffix}"
    await page.get_by_role("link", name="Machines", exact=True).click()
    await expect(page.get_by_role("button", name="Add item")).to_be_hidden()
    await page.get_by_role("link", name="Mill 01").click()
    slot = page.locator('[data-slot="T4"]')
    await expect(slot).to_contain_text("In spindle")
    await expect(page.locator('[data-slot="T5"]')).to_contain_text("Pocket 7")
    await slot.click()
    dialog = page.get_by_role("dialog")
    await page.screenshot(path=f"{path}-spindle.png", animations="disabled")
    await dialog.get_by_role("button", name="Pair inventory").click()
    await expect(dialog.get_by_role("option").first).to_contain_text("Carbide drill")
    await page.screenshot(path=f"{path}-cutters.png", animations="disabled")
    if from_bin:
        await dialog.get_by_role("combobox").fill("DR-06")
    await dialog.get_by_role("option", name="Carbide drill").click()
    await expect(
        dialog.get_by_role("img", name="T4 assembly schematic")
    ).to_be_visible()
    await page.screenshot(path=f"{path}-pair.png", animations="disabled")
    boxes = await dialog.locator(".dialog-footer button:visible").evaluate_all(
        "buttons => buttons.map(b => b.getBoundingClientRect().toJSON())"
    )
    assert len(boxes) == 2, boxes
    assert all(b["height"] >= 44 and b["width"] >= 44 for b in boxes), boxes
    assert abs(boxes[0]["y"] - boxes[1]["y"]) < 2, boxes
    assert await dialog.evaluate("el => el.scrollWidth <= el.clientWidth")
    await expect(dialog.get_by_role("button", name="Pair extra")).to_be_enabled()
    choice = "Use 1 spare" if from_bin else "Pair extra"
    await dialog.get_by_role("button", name=choice, exact=True).click()
    await expect(dialog).to_be_hidden()
    await expect(
        page.get_by_text(
            "Used 1 spare" if from_bin else "Spares unchanged", exact=False
        )
    ).to_be_visible()
    await expect(slot).to_contain_text("Carbide drill")
    await page.screenshot(
        path=f"{path}-tools.png", animations="disabled", full_page=True
    )
    await slot.click()
    await expect(
        dialog.get_by_role(
            "img", name="T4 assembly schematic: ER32 collet chuck, Carbide drill"
        )
    ).to_be_visible()
    assert await dialog.evaluate("el => el.scrollWidth<=el.clientWidth")
    assert await page.locator("ha-shop-panel").evaluate(
        "el => el.scrollWidth<=el.clientWidth"
    )
    await page.screenshot(path=f"{path}-assembly.png", animations="disabled")
    await dialog.get_by_role("button", name="Report broken").click()
    await expect(dialog.get_by_label("Which piece?")).to_have_count(0)
    await expect(dialog.get_by_text("Mill 01 · T4", exact=True)).to_be_visible()
    await page.screenshot(path=f"{path}-mark-broken.png", animations="disabled")
    await dialog.get_by_role("button", name="Mark broken").click()
    await expect(dialog).to_be_hidden()
    await expect(slot).not_to_contain_text("Carbide drill")
    await expect(slot).to_contain_text("ER32 collet chuck")
    await slot.click()
    await expect(dialog.get_by_text("Not paired")).to_be_visible()
    await page.screenshot(path=f"{path}-holder-left.png", animations="disabled")
    await dialog.get_by_role("button", name="Close").click()
    await page.get_by_role("link", name="All machines").click()
    await page.get_by_role("link", name="Lathe 02").click()
    await expect(page.get_by_text("Machine offline.", exact=False)).to_be_visible()
    await expect(page.locator("[data-slot]")).to_have_count(0)
    await page.get_by_role("link", name="Inventory", exact=True).click()
    await expect(page.get_by_role("link", name="Carbide drill")).to_contain_text(
        "3 available" if from_bin else "4 available"
    )
    await expect(page.get_by_role("link", name="Carbide drill")).to_contain_text(
        "1 broken"
    )


@pytest.mark.parametrize("width,height", [(320, 720), (390, 844), (1280, 900)])
@pytest.mark.parametrize("theme", ["light", "dark"])
@pytest.mark.parametrize("receipt_quantity", [None])
async def test_slot_first_already_installed_without_count(
    page: Page, width: int, height: int, theme: Literal["light", "dark"]
) -> None:
    """On the floor: recognize a tool, not a SKU, bin count or holder."""
    await page.set_viewport_size({"width": width, "height": height})
    await page.emulate_media(color_scheme=theme)
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)

    async def capture(step: str) -> None:
        assert await page.locator("ha-shop-panel").evaluate(
            "el=>el.scrollWidth<=el.clientWidth"
        )
        await page.screenshot(
            path=folder / f"{width}-{theme}-{step}.png", animations="disabled"
        )

    await page.get_by_role("link", name="Machines", exact=True).click()
    await expect(page.get_by_role("link", name="Mill 01")).to_be_visible()
    await capture("00-machines")
    await page.get_by_role("link", name="Mill 01").click()
    target = page.locator('[data-slot="T17"]')
    await expect(target).to_contain_text("Pocket 6")
    await capture("01-slots")
    await target.click()
    dialog = page.get_by_role("dialog")
    first = dialog.get_by_role("option").first
    await expect(first).to_contain_text("Spot drill, 3 mm")
    assert not await dialog.get_by_role("combobox").evaluate("el=>el.matches(':focus')")
    await capture("02-find")
    await first.click()
    await expect(dialog.get_by_role("combobox")).to_be_hidden()
    await expect(
        dialog.get_by_role("img", name="T17 assembly schematic")
    ).to_be_visible()
    await expect(dialog.get_by_role("button", name="Use 1 spare")).to_be_hidden()
    assert await dialog.locator(".dialog-body").evaluate(
        "el=>el.scrollWidth<=el.clientWidth+1"
    )
    await capture("03-confirm")
    change = dialog.get_by_role("button", name="Change tool")
    await change.click()
    search = dialog.get_by_role("combobox")
    await expect(first).to_be_visible()
    await expect(search).not_to_be_focused()
    await first.click()
    await change.press("Enter")
    await expect(search).to_be_focused()
    await search.fill("spot")
    await search.press("ArrowDown")
    await search.press("Enter")
    await dialog.get_by_role("button", name="Already installed").click()
    await expect(dialog).to_be_hidden()
    await expect(target).to_contain_text("Spot drill, 3 mm")
    await expect(page.get_by_text("Spares unchanged", exact=False)).to_be_visible()
    await page.screenshot(
        path=folder / f"{width}-{theme}-04-saved.png",
        animations="disabled",
        full_page=True,
    )
    await target.click()
    await capture("04-paired")
    await expect(dialog.get_by_text("Not paired")).to_be_visible()
    await expect(dialog.get_by_role("button", name="Report broken")).to_be_visible()
    await dialog.get_by_role("link", name="Spot drill").click()
    await expect(
        dialog.get_by_text("Recorded as already installed", exact=True)
    ).to_be_visible()
    await expect(dialog.get_by_role("button", name="Confirm count")).to_be_visible()
    await expect(
        dialog.get_by_text("Ramp: quantity unknown.", exact=False)
    ).to_be_visible()
    await capture("05-history")
    await dialog.get_by_role("button", name="Undo last change").click()
    await dialog.get_by_role("button", name="Undo", exact=True).click()
    await expect(dialog).to_be_hidden()
    await expect(target).not_to_contain_text("Spot drill, 3 mm")


@pytest.mark.parametrize("theme", ["light", "dark"])
async def test_item_first_record_machine_then_resolve_position(
    page: Page, theme: Literal["light", "dark"]
) -> None:
    await page.set_viewport_size({"width": 390, "height": 844})
    await page.emulate_media(color_scheme=theme)
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    path = folder / f"390-{theme}"
    row = page.get_by_role("link", name="Spot drill")
    await embedded_panel(page)
    await page.get_by_role("searchbox", name="Search inventory").fill("3mm")
    await expect(page.locator("[data-item]")).to_have_count(1)
    await page.screenshot(path=f"{path}-a-start.png", animations="disabled")
    await row.click()
    dialog = page.get_by_role("dialog")
    await expect(dialog.get_by_text("Ramp purchase", exact=True)).to_be_visible()
    await expect(dialog.get_by_text("5 available", exact=True)).to_be_visible()
    await expect(dialog.get_by_text("Needs count")).to_have_count(0)
    await expect(dialog.get_by_text("0 available", exact=False)).to_have_count(0)
    await page.screenshot(path=f"{path}-a-item.png", animations="disabled")
    pair = dialog.get_by_role("button", name="Pair to machine")
    await expect_touch_target(pair)
    await pair.click()
    await page.screenshot(path=f"{path}-a-select.png", animations="disabled")
    machine = dialog.get_by_role("combobox", name="Machine")
    await expect_touch_target(machine)
    await machine.select_option("lathe")
    await expect(dialog.get_by_label("Tool number")).to_be_empty()
    await page.screenshot(path=f"{path}-b-machine.png", animations="disabled")
    await expect(dialog.get_by_text("5 → 4 available", exact=False)).to_be_visible()
    save = dialog.get_by_role("button", name="Use 1 spare")
    await expect_touch_target(save)
    await save.click()
    await expect(dialog).to_be_hidden()
    await expect(row).to_contain_text("Lathe 02")
    await expect(row).to_contain_text("Position pending")
    await expect(row).to_contain_text("4 available")
    await page.screenshot(
        path=f"{path}-c-recorded.png", animations="disabled", full_page=True
    )
    await page.get_by_role("link", name="Machines", exact=True).click()
    await expect(page.get_by_role("link", name="Lathe 02")).to_be_visible()
    await page.screenshot(path=f"{path}-c-lathe.png", animations="disabled")
    await page.get_by_role("link", name="Lathe 02").click()
    await expect(page.locator("[data-slot]")).to_have_count(0)
    await page.screenshot(path=f"{path}-d-pending.png", animations="disabled")
    await page.get_by_role("link", name="Spot drill").click()
    confirm = dialog.get_by_role("button", name="Save position")
    await expect(confirm).to_be_disabled()
    await dialog.get_by_label("Tool number").fill("07")
    await page.screenshot(path=f"{path}-e-position.png", animations="disabled")
    await confirm.click()
    await expect(dialog).to_be_hidden()
    await expect(page.locator('[data-slot="T7"]')).to_contain_text("Spot drill")
    await expect(page.get_by_role("heading", name="Position pending")).to_be_hidden()
    await page.screenshot(path=f"{path}-f-confirmed.png", animations="disabled")
    await page.get_by_role("link", name="Inventory", exact=True).click()
    await row.click()
    await expect(dialog.get_by_text("Position confirmed", exact=True)).to_be_visible()
    await expect(row).to_contain_text("4 available")
    await expect(dialog.get_by_role("button", name="Adjust count")).to_be_visible()
    await dialog.get_by_role("button", name="Report broken").click()
    await dialog.get_by_label("Which piece?").select_option(label="Lathe 02 · T7")
    await dialog.get_by_role("button", name="Mark broken").click()
    await expect(row).to_contain_text("1 broken")
    await expect(row).not_to_contain_text("Lathe 02")


async def test_pair_counted_item_without_spending_or_moving_its_spares(
    page: Page,
) -> None:
    await page.set_viewport_size({"width": 390, "height": 844})
    row = page.get_by_role("link", name="Carbide drill")
    await row.click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_role("button", name="Pair to machine").click()
    await dialog.get_by_role("combobox", name="Machine").select_option("mill")
    await dialog.get_by_label("Tool number").select_option("T4")
    await expect(
        dialog.get_by_role(
            "img", name="T4 assembly schematic: ER32 collet chuck, Carbide drill"
        )
    ).to_be_visible()
    await dialog.get_by_role("button", name="Pair extra").click()
    await expect(dialog).to_be_hidden()
    await expect(row).to_contain_text("4 available")
    await expect(row).to_contain_text("Mill 01 · T4")
    await page.get_by_role("searchbox").fill("Mill 01 T4")
    await expect(row).to_be_visible()
    await row.click()
    await dialog.get_by_role("button", name="Report broken").click()
    which = dialog.get_by_label("Which piece?")
    await expect(which).to_have_value("")
    await expect(which).to_contain_text("Mill 01 · T4")
    await expect(which).to_contain_text("Spare")
    await dialog.get_by_role("button", name="Cancel").click()
    await dialog.get_by_role("button", name="Pair to machine").click()
    await dialog.get_by_role("combobox", name="Machine").select_option("mill")
    assert await dialog.locator('option[value="T4"]').count() == 0
    await expect(dialog.get_by_text("Already here: T4", exact=False)).to_be_visible()
    await expect(dialog.get_by_role("button", name="Use 1 spare")).to_be_visible()
    await dialog.get_by_role("button", name="Close").click()
    await expect(dialog).to_be_hidden()
    await expect(row).to_contain_text("4 available")


async def expect_touch_target(control: Locator) -> None:
    await expect(control).to_be_in_viewport(ratio=1)
    box = await control.bounding_box()
    assert box is not None and min(box["width"], box["height"]) >= 44


async def test_direct_machine_link_does_not_draw_the_hidden_gallery(page: Page) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    await page.reload()
    await page.get_by_label("API credential").fill(TOKEN)
    await page.get_by_role("button", name="Connect").click()
    await expect(page.locator('[data-slot="T4"]')).to_be_visible()
    await expect(page.locator("#rows [data-item]")).to_have_count(0)
    await page.get_by_role("link", name="Inventory", exact=True).click()
    await expect(page.locator('[data-item="bit"] .kit-preview svg')).to_be_visible()


async def test_shop_floor_shorthand_in_both_searches(page: Page, service: str) -> None:
    # The cutter's measurement is in the product definition, not its name.
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as session:
        for key, name, kind, part, geometry in [
            ("gauge", "Z gauge", "measuring_tool", "EX-12", {}),
            ("stub", "Stub cutter", "end_mill", "EX-120", {"diameter_mm": 6.35}),
        ]:
            item = {
                "id": key,
                "product": {
                    "id": key,
                    "kind": kind,
                    "name": name,
                    "manufacturer": "Example",
                    "part_number": part,
                    "geometry": geometry,
                },
                "quantity": 1,
            }
            async with session.post(
                "/v1/inventory", json=item, headers={"Idempotency-Key": key}
            ) as response:
                assert response.status == 200, await response.text()
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.get_by_role("link", name="Z gauge")).to_be_visible()
    search = page.get_by_role("searchbox")
    await search.fill("ex12")
    await expect(page.locator("#rows [data-item]")).to_have_count(2)
    await expect(page.locator("#rows [data-item]").first).to_contain_text("Z gauge")
    for value, name in [
        ("dr06", "Carbide drill"),
        ("3mm", "Spot drill"),
        ("3.0 mm", "Spot drill"),
        ("6.35mm", "Stub cutter"),
        ("mill 01 T04", "ER32 collet chuck"),
    ]:
        await search.fill(value)
        await expect(page.locator("#rows [data-item]")).to_have_count(1)
        await expect(page.locator("#rows")).to_contain_text(name)
        await expect(search).to_be_focused()
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    await page.locator('[data-slot="T17"]').click()
    dialog = page.get_by_role("dialog")
    picker = dialog.get_by_role("combobox")
    for value, name in [
        ("3mm", "Spot drill"),
        ("6.350 mm", "Stub cutter"),
        ("DR06", "Carbide drill"),
    ]:
        await picker.fill(value)
        await expect(dialog.get_by_role("option")).to_have_count(1)
        await expect(dialog.get_by_role("option")).to_contain_text(name)
    await picker.press("ArrowDown")
    await picker.press("Enter")
    await expect(dialog.get_by_text("Carbide drill, 6 mm", exact=True)).to_be_visible()
    await expect(dialog.get_by_role("button", name="Pair extra")).to_be_enabled()


async def test_full_shop_on_a_phone(service: str, page: Page) -> None:
    """Keep every part reachable, without drawing every illustration up front."""
    await page.set_viewport_size({"width": 390, "height": 844})
    batch = {
        "lines": [
            {
                "name": f"Stub drill {n:03d}, {'13' if n % 2 else '0.3'} mm",
                "manufacturer": f"Maker {n % 28}",
                "part_number": f"SD-{n:04d}",
                "kind": "drill",
                "quantity": 1,
                "source_key": f"{n:064x}",
            }
            for n in range(413)
        ]
    }
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as session:
        async with session.post("/v1/imports/preview", json=batch) as response:
            review = (await response.json())["review"]
        async with session.post(
            "/v1/imports",
            json={"batch": batch, "review": review},
            headers={"Idempotency-Key": "catalog"},
        ) as response:
            assert response.status == 200
    # Report wall time rather than gate on shared CI runner speed. Force layout
    # after each input so the timings include updating the actual gallery.
    timing = await page.locator("#refresh").evaluate(
        """async button => {
          const root = button.getRootNode(), rows = root.querySelector("#rows");
          const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
          const start = performance.now();
          button.click();
          while (button.disabled) await frame();
          await frame();
          await frame();
          const ready = performance.now() - start;
          const items = rows.children.length;
          const previews = rows.querySelectorAll(".kit-preview svg").length;
          const search = root.querySelector("#search");
          const filters = [];
          const keys = ["s", "sd", "sd-", "sd-0", "sd-04", "sd-041", "sd-0412", ""];
          for (const value of keys) {
            search.value = value;
            const before = performance.now();
            search.dispatchEvent(new Event("input", {bubbles: true}));
            rows.getBoundingClientRect();
            filters.push(performance.now() - before);
            await frame();
          }
          return {items, previews, refresh_ms: ready, filter_ms: filters};
        }"""
    )
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    await asyncio.to_thread(
        (folder / "catalog.json").write_text, json.dumps(timing, indent=2)
    )
    assert timing["items"] == 418
    assert 0 < timing["previews"] < 40
    last_card = page.get_by_role("link", name="Stub drill 412")
    await last_card.scroll_into_view_if_needed()
    await expect(last_card.locator(".kit-preview svg")).to_be_visible()
    await last_card.press("Enter")
    dialog = page.get_by_role("dialog")
    await expect(dialog.get_by_role("heading", name="Stub drill 412")).to_be_visible()
    await page.keyboard.press("Escape")
    await expect(last_card).to_be_focused()
    await expect(last_card).to_be_in_viewport()
    search = page.get_by_role("searchbox")
    await search.fill("3mm")
    await expect(page.locator("#rows [data-item]")).to_have_count(1)
    await expect(page.locator("#rows")).to_contain_text("Spot drill")
    await search.fill("sd0412")
    await expect(last_card).to_be_visible()
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    await page.locator('[data-slot="T4"]').click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_role("button", name="Pair inventory").click()
    last = dialog.get_by_role("option", name="Stub drill 412")
    await expect(last).to_have_count(1)
    await last.click()
    await expect(dialog.get_by_role("button", name="Use 1 spare")).to_be_enabled()
    await expect(dialog.get_by_text("1 → 0 available", exact=False)).to_be_visible()


async def test_check_an_existing_cutter_when_haas_first_reports_its_type(
    service: str, page: Page, reported_types: dict[int, str]
) -> None:
    await page.set_viewport_size({"width": 390, "height": 844})
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    slot = page.locator('[data-slot="T12"]')
    await slot.click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_role("option", name="Carbide drill").click()
    await dialog.get_by_role("button", name="Pair extra").click()
    await expect(slot).to_contain_text("Carbide drill")
    await expect(slot).not_to_contain_text("Check pairing")
    reported_types[12] = "Drill"
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as session:
        async with asyncio.timeout(24):
            while True:
                async with session.get("/v1/machines/mill/tools") as response:
                    assert response.status == 200
                    if "T12" in (await response.json())["needs_review"]:
                        break
                await asyncio.sleep(0.25)
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(slot).to_contain_text("Check pairing")
    await slot.click()
    await expect(dialog.get_by_text("without a live type", exact=False)).to_be_visible()
    await dialog.get_by_role("button", name="Check cutter").click()
    await expect(dialog.get_by_text("Haas type: Drill", exact=False)).to_be_visible()
    await dialog.get_by_role("button", name="Confirm cutter").click()
    await expect(dialog).to_be_hidden()
    await expect(slot).not_to_contain_text("Check pairing")
    await expect(slot).to_contain_text("Carbide drill")
    await page.get_by_role("link", name="Inventory", exact=True).click()
    await expect(page.get_by_role("link", name="Carbide drill")).to_contain_text(
        "4 available"
    )


@asynccontextmanager
async def pending_response(
    page: Page,
    pattern: str,
    trigger: Locator,
    result: Literal["unchanged", "offline", "unavailable"] = "unchanged",
) -> AsyncGenerator[None]:
    """Hold one real response until the operator has taken another action."""
    sent, release, finished = asyncio.Event(), asyncio.Event(), asyncio.Event()
    calls = 0

    async def hold(route: Route) -> None:
        nonlocal calls
        calls += 1
        response = await route.fetch()
        sent.set()
        await release.wait()
        if result == "offline":
            fleet = await response.json()
            fleet["status"] = "unavailable"
            for machine in fleet["machines"]:
                machine.update(available=False, tools=None, table_complete=False)
            await route.fulfill(json=fleet)
        elif result == "unavailable":
            await route.fulfill(status=503)
        else:
            await route.fulfill(response=response)
        finished.set()

    await page.route(pattern, hold)
    try:
        await trigger.click()
        async with asyncio.timeout(5):
            await sent.wait()
        yield
    finally:
        release.set()
        async with asyncio.timeout(5):
            await finished.wait()
        await page.unroute(pattern, hold)
    assert calls == 1


async def embedded_panel(page: Page, path: str = "/ha-shop") -> None:
    """Load the HA panel element with the same temporary backend as standalone."""
    await page.evaluate(
        """([token,path]) => {
          history.replaceState(null, "", path);
          const panel = document.createElement("ha-shop-panel");
          panel.hass = {
            user: {id: "operator"},
            fetchWithAuth: (url, init) => {
              init.headers.Authorization = "Bearer " + token;
              return fetch(url.replace("/api/ha_shop/", "/"), init);
            },
          };
          document.querySelector("ha-shop-panel").replaceWith(panel);
        }""",
        [TOKEN, path],
    )
    await expect(page.get_by_role("button", name="Toggle sidebar")).to_be_visible()
    await expect(page.get_by_role("link", name="Carbide drill")).to_be_visible()


@pytest.mark.parametrize("code", [401, 403])
async def test_denied_panel_refresh_forgets_inventory(page: Page, code: int) -> None:
    await embedded_panel(page)
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    await expect(page.locator('[data-slot="T4"]')).to_be_visible()
    await page.route("**/v1/machines", lambda route: route.fulfill(status=code))
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.locator("#problem")).to_be_visible()
    await expect(page.locator("[data-item], [data-slot]")).to_have_count(0)
    await expect(page.locator("#views")).to_be_hidden()
    await expect(page.get_by_role("button", name="Connect")).to_have_count(0)
    await page.unroute("**/v1/machines")
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.get_by_role("link", name="Carbide drill")).to_be_visible()
    assert page.url.endswith("/ha-shop")


async def test_user_switch_drops_the_old_form_and_late_save(page: Page) -> None:
    await embedded_panel(page)
    await page.get_by_role("searchbox").fill("DR-06")
    await page.get_by_role("link", name="Carbide drill").click()
    await page.get_by_role("button", name="Report broken").click()
    await page.get_by_label("Note (optional)").fill("Private note")
    submit = page.get_by_role("button", name="Mark broken")
    async with pending_response(page, "**/v1/inventory/bit/events", submit):
        await page.locator("ha-shop-panel").evaluate(
            """panel => { panel.hass = {
              user: {id: "other"},
              fetchWithAuth: async () => new Response(null, {status: 403}),
            }; }"""
        )
    await expect(page.locator("#problem")).to_be_visible()
    await expect(page.locator("#dialog")).to_be_hidden()
    await expect(page.locator("#search")).to_have_value("")
    await expect(page.locator("[data-item], [data-slot], #edit")).to_have_count(0)
    await expect(page.locator("#notice")).not_to_contain_text("Carbide drill")


async def test_history_denial_also_clears_open_details(page: Page) -> None:
    await embedded_panel(page)
    await page.route("**/v1/inventory/bit/events?*", lambda r: r.fulfill(status=403))
    await page.get_by_role("link", name="Carbide drill").click()
    await expect(page.locator("#problem")).to_be_visible()
    await expect(page.locator("#dialog")).to_be_hidden()
    await expect(page.locator("[data-item], #body > *, #bottom > *")).to_have_count(0)


async def test_losing_control_reloads_read_only_access(page: Page) -> None:
    await embedded_panel(page)
    await page.get_by_role("link", name="Carbide drill").click()
    await page.get_by_role("button", name="Report broken").click()
    await page.route("**/v1/inventory/bit/events", lambda r: r.fulfill(status=403))
    await page.route(
        "**/v1/system",
        lambda r: r.fulfill(json={"version": "0.3.0", "access": "reader"}),
    )
    await page.get_by_role("button", name="Mark broken").click()
    await expect(page.locator("#dialog")).to_be_hidden()
    await expect(page.get_by_text("Read only", exact=True)).to_be_visible()
    await expect(page.get_by_role("button", name="Add item")).to_be_hidden()
    await page.get_by_role("link", name="Carbide drill").click()
    await expect(page.get_by_role("button", name="Report broken")).to_have_count(0)


async def test_failed_refresh_shows_only_confirmed_pairings(page: Page) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    paired = page.locator('[data-slot="T4"]')
    unpaired = page.locator('[data-slot="T17"]')
    await expect(paired).to_contain_text("In spindle")
    await expect(unpaired).to_be_visible()
    await page.route("**/v1/machines", lambda route: route.fulfill(status=503))
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.locator("#problem")).to_be_visible()
    await expect(paired).to_contain_text("ER32 collet chuck")
    await expect(paired).to_contain_text("Paired only")
    await expect(page.locator("#machines")).not_to_contain_text("Online")
    await expect(unpaired).to_have_count(0)
    await expect(page.locator("#manual-pair")).to_have_count(0)
    await paired.click()
    await expect(page.get_by_role("button", name="Pair inventory")).to_have_count(0)
    await page.get_by_role("button", name="Close").click()
    await page.unroute("**/v1/machines")
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(paired).to_contain_text("In spindle")
    await expect(unpaired).to_be_visible()


async def test_one_refresh_in_flight_even_on_a_slow_feed(page: Page) -> None:
    await page.clock.install()
    await embedded_panel(page)
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    refresh = page.get_by_role("button", name="Refresh inventory")
    async with pending_response(page, "**/v1/machines", refresh, "unavailable"):
        await page.clock.fast_forward(16000)
    await expect(page.locator('[data-slot="T4"]')).to_contain_text("Paired only")
    await expect(page.locator("#refresh")).to_be_enabled()


async def test_pending_sign_in_cannot_replace_the_inflight_credential(
    page: Page,
) -> None:
    await page.get_by_role("button", name="Sign out").click()
    credential = page.get_by_label("API credential")
    await credential.fill(TOKEN)
    connect = page.get_by_role("button", name="Connect")
    async with pending_response(page, "**/v1/system", connect):
        await expect(connect).to_be_disabled()
        await expect(credential).to_be_disabled()
    await expect(page.get_by_role("link", name="Carbide drill")).to_be_visible()
    await page.get_by_role("button", name="Sign out").click()
    await expect(credential).to_be_enabled()
    await expect(credential).to_have_value("")


async def test_picker_cannot_outlive_the_table_that_opened_it(page: Page) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    dialog = page.get_by_role("dialog")
    refresh = page.get_by_role("button", name="Refresh inventory")
    async with pending_response(page, "**/v1/machines", refresh, "offline"):
        await page.locator('[data-slot="T17"]').click()
        await dialog.get_by_role("option", name="Spot drill").click()
        await expect(dialog.get_by_role("button", name="Pair extra")).to_be_enabled()
    await expect(dialog.get_by_role("heading", name="Slot unavailable")).to_be_visible()
    await expect(dialog.get_by_role("button", name="Pair extra")).to_have_count(0)


async def test_late_pairing_refresh_does_not_overwrite_another_edit(page: Page) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    await page.locator('[data-slot="T17"]').click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_role("option", name="Spot drill").click()
    await page.route("**/v1/inventory/*/events", lambda r: r.fulfill(status=409))
    await dialog.get_by_role("button", name="Pair extra").click()
    refresh = dialog.get_by_role("button", name="Refresh", exact=True)
    note = dialog.get_by_label("Note (optional)")
    async with pending_response(page, "**/v1/machines", refresh):
        await dialog.get_by_role("button", name="Close").click()
        await expect(dialog).to_be_hidden()
        await page.get_by_role("link", name="Inventory", exact=True).click()
        await page.get_by_role("link", name="Carbide drill").click()
        await dialog.get_by_role("button", name="Report broken").click()
        await note.fill("Tip damage")
    await expect(page.locator("#refresh")).to_be_enabled()
    await expect(note).to_have_value("Tip damage")


async def test_back_during_a_save_preserves_the_next_edit(page: Page) -> None:
    await page.get_by_role("link", name="Carbide drill").click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_role("button", name="Report broken").click()
    note = dialog.get_by_label("Note (optional)")
    submit = dialog.get_by_role("button", name="Mark broken")
    async with pending_response(page, "**/v1/inventory/bit/events", submit):
        await page.go_back()
        await expect(dialog).to_be_hidden()
        await page.get_by_role("link", name="Square end mill").click()
        await dialog.get_by_role("button", name="Report broken").click()
        which = dialog.get_by_role("combobox", name="Which piece?")
        await which.select_option("spare")
        await note.fill("Chipped flute")
    await expect(page.locator('[data-item="bit"]')).to_contain_text("1 broken")
    await expect(which).to_have_value("spare")
    await expect(note).to_have_value("Chipped flute")
    await expect(submit).to_be_enabled()


async def test_delayed_inventory_refresh_drops_a_removed_holder(
    service: str, page: Page
) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    # A second operator removes the holder, with no change to Haas telemetry.
    await change_bin(
        service,
        "remove-holder",
        "taper",
        {"action": "remove", "mount": {"machine_id": "mill", "slot": "T4"}},
    )
    refresh = page.get_by_role("button", name="Refresh inventory")
    dialog = page.get_by_role("dialog")
    holder = dialog.get_by_text("With ER32 collet chuck")
    async with pending_response(page, "**/v1/inventory?*", refresh):
        await page.locator('[data-slot="T4"]').click()
        await dialog.get_by_role("button", name="Pair inventory").click()
        await dialog.get_by_role("option", name="Carbide drill").click()
        await expect(holder).to_be_visible()
    await expect(page.locator("#refresh")).to_be_enabled()
    await expect(holder).to_have_count(0)
    await dialog.get_by_role("option", name="Carbide drill").click()
    await expect(dialog.get_by_text("Schematic · Not to scale")).to_be_visible()


@pytest.mark.parametrize("root", ["/ha-shop", "/ha-shop/"])
async def test_switch_views_in_native_panel_keeps_ha_history(
    page: Page, service: str, root: str
) -> None:
    await embedded_panel(page, root)
    inventory = page.get_by_role("link", name="Inventory", exact=True)
    machines = page.get_by_role("link", name="Machines", exact=True)
    await expect(inventory).to_have_attribute("href", service + root)
    await page.get_by_role("searchbox").fill("DR06")
    await machines.click()
    await expect(machines).to_have_attribute("aria-current", "page")
    await inventory.click()
    await expect(page).to_have_url(service + root)
    await expect(inventory).to_have_attribute("aria-current", "page")
    await expect(page.get_by_role("searchbox")).to_have_value("DR06")
    await machines.click()
    await page.get_by_role("link", name="Mill 01").click()
    await inventory.press("Enter")
    await expect(page.locator("#machines")).to_be_hidden()
    await expect(page.locator("#inventory")).to_be_visible()
    await page.go_back()
    await expect(page.locator("#slot-T4")).to_be_visible()
    await page.go_forward()
    await expect(inventory).to_have_attribute("aria-current", "page")
    await expect(page.get_by_role("searchbox")).to_have_value("DR06")
    await expect(page.locator("[data-item]")).to_have_count(1)


@pytest.mark.parametrize("width", [320, 390, 1280])
@pytest.mark.parametrize("theme", ["light", "dark"])
async def test_filters_on_the_floor(
    page: Page, width: int, theme: Literal["light", "dark"]
) -> None:
    await page.set_viewport_size({"width": width, "height": 844})
    await page.emulate_media(color_scheme=theme)
    await embedded_panel(page)
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    path = folder / f"{width}-{theme}-filter"
    await expect(page.locator("#result-count")).to_have_text("5 items")
    await page.screenshot(path=f"{path}-inventory.png", animations="disabled")
    filter_panel = page.locator("#equipment-filters")
    if not await filter_panel.evaluate("el=>el.open"):
        await filter_panel.locator("summary").click()
    await filter_panel.get_by_role(
        "combobox", name="Installed on", exact=True
    ).select_option("mill")
    await expect(page.locator("#result-count")).to_have_text("2 of 5 items")
    await filter_panel.get_by_role("combobox", name="Status", exact=True).select_option(
        "broken"
    )
    await expect(page.locator("[data-item]")).to_have_count(1)
    await expect(page.locator("[data-item]")).to_contain_text("Square end mill")
    await page.screenshot(path=f"{path}-open.png", animations="disabled")
    await filter_panel.locator("summary").click()
    await page.screenshot(path=f"{path}-active.png", animations="disabled")
    await page.get_by_role("button", name="Remove Broken").press("Enter")
    await expect(
        page.get_by_role("button", name="Remove Installed on Mill 01")
    ).to_be_focused()
    await expect(page.locator("[data-item]")).to_have_count(2)
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    search = page.get_by_role("searchbox", name="Find tool")
    pairing = page.get_by_role("combobox", name="Pairing")
    visible = page.locator("[data-slot]:visible")
    await expect(visible).to_have_count(4)
    await expect(visible.first).to_have_attribute("data-slot", "T4")
    await expect_touch_target(search)
    await expect_touch_target(pairing)
    await search.fill("t04")
    await expect(visible).to_have_count(1)
    await expect(visible).to_have_attribute("data-slot", "T4")
    await search.fill("pocket 7")
    await expect(visible).to_have_attribute("data-slot", "T5")
    await search.fill("H120")
    await expect(visible).to_have_attribute("data-slot", "T4")
    await pairing.select_option("empty")
    await expect(visible).to_have_count(0)
    await page.get_by_role("button", name="Show all", exact=True).click()
    await expect(search).to_have_value("")
    await pairing.select_option("partial")
    await expect(visible).to_have_count(2)
    await search.fill("ER32")
    await page.screenshot(path=f"{path}-slots.png", animations="disabled")
    await visible.click()
    await page.get_by_role("button", name="Close", exact=True).click()
    await expect(search).to_have_value("ER32")
    await expect(pairing).to_have_value("partial")
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.locator("#refresh")).to_be_enabled()
    await expect(visible).to_have_count(1)
    await expect(visible).to_have_attribute("data-slot", "T4")
    await page.get_by_role("link", name="Inventory", exact=True).click()
    await expect(page.locator("#result-count")).to_have_text("2 of 5 items")
    await page.get_by_role("button", name="Clear filters").click()
    await expect(filter_panel.locator("summary")).to_be_focused()
    await expect(page.locator("#result-count")).to_have_text("5 items")
    await expect(page.get_by_role("group", name="Active filters")).to_have_count(0)
    assert await page.locator("ha-shop-panel").evaluate(
        "p=>p.scrollWidth<=p.clientWidth+1"
    )


@pytest.mark.parametrize("width", [320, 390, 1280])
@pytest.mark.parametrize("theme", ["light", "dark"])
async def test_replace_break_correct_and_flag(
    page: Page, width: int, theme: Literal["light", "dark"]
) -> None:
    await page.set_viewport_size({"width": width, "height": 844})
    await page.emulate_media(color_scheme=theme)
    await embedded_panel(page)
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    path = folder / f"{width}-{theme}-break"
    dialog = page.get_by_role("dialog")
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    slot = page.locator("#slot-T5")
    await slot.click()
    await dialog.get_by_role("button", name="Report broken").click()
    await expect(dialog.get_by_label("Which piece?")).to_have_count(0)
    swap = dialog.get_by_role("checkbox", name="Replaced with an identical spare")
    await expect(swap).not_to_be_checked()
    await swap.check()
    await expect(dialog).to_contain_text("1 → 0 available")
    mark = dialog.get_by_role("button", name="Log swap")
    await expect_touch_target(mark)
    await page.screenshot(path=f"{path}-replace.png", animations="disabled")
    await mark.click()
    await expect(dialog).to_be_hidden()
    await expect(slot).to_contain_text("Square end mill")
    await expect(page.get_by_role("button", name="Undo break")).to_be_visible()
    await expect(page.locator("#notice")).to_contain_text("Mill 01 · T5 · EM-16")
    await page.screenshot(path=f"{path}-saved.png", animations="disabled")
    await page.get_by_role("button", name="Undo break").click()
    await dialog.get_by_role("button", name="Undo", exact=True).click()
    await expect(dialog).to_be_hidden()
    await expect(slot).to_contain_text("Square end mill")
    await page.get_by_role("link", name="Inventory", exact=True).click()
    row = page.locator('[data-item="cut"]')
    await expect(row).to_contain_text("1 available")
    await expect(row).to_contain_text("1 broken")
    await row.click()
    await dialog.get_by_role("button", name="Report broken").click()
    which = dialog.get_by_label("Which piece?")
    await which.select_option("0")
    await swap.check()
    await which.select_option("spare")
    await expect(swap).to_have_count(0)
    await dialog.get_by_role("button", name="Mark broken", exact=True).click()
    await expect(row).to_contain_text("2 broken")
    await expect(row).to_contain_text("0 available")
    await expect(row).to_contain_text("T5")
    await page.locator("#notice").get_by_role("button", name="Request reorder").click()
    await expect(dialog).to_contain_text("does not place an order")
    await dialog.get_by_role("button", name="Flag for reorder").click()
    await expect(row).to_contain_text("Reorder")
    await row.click()
    await dialog.get_by_role("button", name="Adjust count").click()
    quantity = dialog.get_by_label("Usable spares counted")
    await expect(quantity).to_have_value("0")
    await quantity.fill("3")
    await dialog.get_by_role("button", name="Save count").click()
    await expect(row).to_contain_text("3 available")
    await expect(row).to_contain_text("2 broken")
    await expect(row).to_contain_text("T5")
    await row.click()
    await dialog.get_by_role("button", name="Repair", exact=True).click()
    await dialog.get_by_role("button", name="Mark repaired").click()
    await expect(row).to_contain_text("4 available")
    await expect(row).to_contain_text("1 broken")
    await row.click()
    await dialog.get_by_text("More actions").click()
    await dialog.get_by_role("button", name="Discard broken").click()
    await dialog.get_by_role("button", name="Discard one").click()
    await expect(row).not_to_contain_text("1 broken")
    await expect(row).to_contain_text("4 available")


async def test_return_cutter_is_not_a_broken_or_removed_holder(page: Page) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    slot = page.locator("#slot-T4")
    await slot.click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_role("button", name="Pair inventory").click()
    await dialog.get_by_role("option", name="Carbide drill").click()
    await dialog.get_by_role("button", name="Use 1 spare").click()
    await expect(slot).to_contain_text("Carbide drill")
    await slot.click()
    await dialog.get_by_role("button", name="Return to stock").click()
    await expect(dialog).to_contain_text("Mill 01 · T4")
    await expect(dialog.get_by_label("Which piece?")).to_have_count(0)
    await dialog.get_by_role("button", name="Return to stock").click()
    await expect(slot).not_to_contain_text("Carbide drill")
    await expect(slot).to_contain_text("ER32 collet chuck")
    await page.get_by_role("link", name="Inventory", exact=True).click()
    await expect(page.locator("#item-bit")).to_contain_text("4 available")
    await expect(page.locator("#item-bit")).not_to_contain_text("broken")


async def change_bin(
    service: str, key: str, item_id: str, change: dict[str, object]
) -> None:
    """Make a concurrent operator change against the actual service."""
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as session:
        async with session.get(f"/v1/inventory/{item_id}") as current:
            etag = current.headers["ETag"]
        async with session.post(
            f"/v1/inventory/{item_id}/events",
            headers={"Idempotency-Key": key, "If-Match": etag},
            json={"change": change},
        ) as response:
            assert response.status == 200, await response.text()


async def test_two_machines_one_bin_never_guesses_the_piece(
    page: Page,
    service: str,
) -> None:
    for mount in [{"machine_id": "mill", "slot": "T4"}, {"machine_id": "lathe"}]:
        await change_bin(
            service,
            "pair-" + mount["machine_id"],
            "bit",
            {"action": "install", "mount": mount},
        )
    await page.get_by_role("button", name="Refresh inventory").click()
    row = page.locator('[data-item="bit"]')
    await expect(row).to_contain_text("2 available")
    machine = page.get_by_role("combobox", name="Installed on", exact=True)
    await machine.select_option("lathe")
    await expect(row).to_contain_text("Lathe 02 · Position pending")
    await expect(row).not_to_contain_text("T4")
    search = page.get_by_role("searchbox", name="Search inventory")
    await search.fill("T4")
    await expect(row).to_have_count(0)
    await search.clear()
    await machine.select_option("mill")
    await expect(row).to_contain_text("Mill 01 · T4")
    await expect(row).not_to_contain_text("Lathe")
    await page.get_by_role("combobox", name="Status").select_option("unslotted")
    await expect(row).to_have_count(0)
    await page.locator("#clear").click()
    await row.click()
    dialog = page.get_by_role("dialog")
    writes = []
    page.on("request", lambda r: writes.append(r.url) if r.method == "POST" else None)
    for label, pieces in [("Report broken", 3), ("Return to stock", 2)]:
        if label == "Return to stock":
            await dialog.get_by_text("More actions").click()
        await dialog.get_by_role("button", name=label).click()
        choice = dialog.get_by_role("combobox", name="Which piece?")
        save = dialog.locator('button[type="submit"]')
        await expect(choice).to_have_value("")
        await expect(choice.locator("option").first).to_have_text("Select a piece")
        await expect(choice.locator("option")).to_have_count(pieces + 1)
        await expect(save).to_be_disabled()
        await choice.select_option("0")
        await expect(save).to_be_enabled()
        await choice.select_option("")
        await expect(save).to_be_disabled()
        await dialog.locator("#edit").evaluate("f => f.requestSubmit()")
        await expect(choice).to_be_visible()
        await dialog.get_by_role("button", name="Cancel").click()
    assert not writes
    await dialog.get_by_role("button", name="Report broken").click()
    await dialog.get_by_role("combobox", name="Which piece?").select_option(
        label="Mill 01 · T4"
    )
    await dialog.get_by_role(
        "checkbox", name="Replaced with an identical spare"
    ).check()
    await dialog.get_by_role("button", name="Log swap").click()
    await expect(row).to_contain_text("1 available")
    await expect(row).to_contain_text("1 broken")
    await expect(row).to_contain_text("Mill 01 · T4")
    assert len(writes) == 1
    await row.click()
    entry = dialog.locator(".kit-activity-feed li").first
    await expect(entry).to_contain_text("Replaced broken piece")
    await expect(entry.locator("p").first).to_have_text("Mill 01 · T4")


async def test_swap_cannot_outlive_the_report_that_allowed_it(page: Page) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    dialog = page.get_by_role("dialog")
    refresh = page.get_by_role("button", name="Refresh inventory")
    async with pending_response(page, "**/v1/machines", refresh, "offline"):
        await page.locator("#slot-T5").click()
        await dialog.get_by_role("button", name="Report broken").click()
        await dialog.get_by_role(
            "checkbox", name="Replaced with an identical spare"
        ).check()
        await expect(dialog.get_by_role("button", name="Log swap")).to_be_enabled()
    await expect(refresh).to_be_enabled()
    await expect(dialog.get_by_role("button", name="Log swap")).to_have_count(0)
    await expect(dialog.get_by_role("button", name="Report broken")).to_be_visible()
    await dialog.get_by_role("button", name="Report broken").click()
    await expect(dialog.get_by_role("checkbox")).to_have_count(0)
    await expect(dialog.get_by_role("button", name="Mark broken")).to_be_enabled()


async def test_same_named_machines_with_identical_tools(
    page: Page, service: str
) -> None:
    for machine_id in ("mill", "lathe"):
        await change_bin(
            service,
            "pair-" + machine_id,
            "bit",
            {"action": "install", "mount": {"machine_id": machine_id, "slot": "T4"}},
        )

    async def twins(route: Route) -> None:
        response = await route.fetch()
        fleet = await response.json()
        for machine in fleet["machines"]:
            machine.update(name="Shop", model="Example")
        await route.fulfill(json=fleet)

    await page.route("**/v1/machines", twins)
    await page.get_by_role("button", name="Refresh inventory").click()
    machine = page.get_by_role("combobox", name="Installed on", exact=True)
    await expect(machine).to_contain_text("Shop (mill)")
    await expect(machine).to_contain_text("Shop (lathe)")
    row = page.locator("#item-bit")
    await row.click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_role("button", name="Report broken").click()
    await dialog.get_by_role("combobox", name="Which piece?").select_option(
        label="Shop (lathe) · T4"
    )
    async with page.expect_request("**/v1/inventory/bit/events") as writing:
        await dialog.get_by_role("button", name="Mark broken").click()
    payload = (await writing.value).post_data_json
    assert payload is not None
    assert payload["change"]["mount"] == {
        "machine_id": "lathe",
        "slot": "T4",
    }
    await expect(row).to_contain_text("1 broken")
    await expect(row).to_contain_text("Shop (mill) · T4")
    await expect(row).not_to_contain_text("lathe")


async def test_a_spare_does_not_depend_on_haas(page: Page) -> None:
    dialog = page.get_by_role("dialog")
    refresh = page.get_by_role("button", name="Refresh inventory")
    note = dialog.get_by_label("Note (optional)")
    async with pending_response(page, "**/v1/machines", refresh, "offline"):
        await page.locator("#item-cut").click()
        await dialog.get_by_role("button", name="Report broken").click()
        await dialog.get_by_role("combobox", name="Which piece?").select_option("spare")
        await note.fill("Chipped in bin")
    await expect(refresh).to_be_enabled()
    await expect(note).to_have_value("Chipped in bin")
    await dialog.get_by_role("button", name="Mark broken").click()
    await expect(page.locator("#notice")).to_contain_text("Spare · Drawer B4")
    await page.locator("#item-cut").click()
    entry = dialog.locator(".kit-activity-feed li").first
    await expect(entry).to_contain_text("Chipped in bin")
    await expect(entry).to_contain_text("Mounted: Mill 01 · T5")


async def test_picker_rechecks_an_unmounted_candidate(page: Page, service: str) -> None:
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    await change_bin(service, "retire-bit", "bit", {"action": "retire"})
    dialog = page.get_by_role("dialog")
    refresh = page.get_by_role("button", name="Refresh inventory")
    option = dialog.get_by_role("option", name="Carbide drill")
    picker = dialog.get_by_role("combobox")
    async with pending_response(page, "**/v1/inventory?*", refresh):
        await page.locator("#slot-T4").click()
        await dialog.get_by_role("button", name="Pair inventory").click()
        await picker.fill("DR06")
        await expect(option).to_be_visible()
    await expect(refresh).to_be_enabled()
    await option.click()
    await expect(dialog).to_contain_text("Stock changed")
    await expect(picker).to_have_value("DR06")
    await expect(option).to_have_count(0)
    await expect(dialog.get_by_role("button", name="Use 1 spare")).to_have_count(0)
    await picker.fill("3mm")
    await dialog.get_by_role("option", name="Spot drill").click()
    await expect(dialog.get_by_role("button", name="Use 1 spare")).to_be_enabled()


async def test_table_finds_serial_sku_and_size_without_confusing_pockets(
    page: Page, service: str
) -> None:
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as session:
        item = {
            "id": "reamer",
            "product": {
                "id": "reamer",
                "name": "Stub reamer",
                "kind": "reamer",
                "manufacturer": "Sample",
                "part_number": "3801",
                "geometry": {"diameter_mm": 6.35},
            },
            "details": {"serial": "5409"},
            "quantity": 1,
        }
        async with session.post(
            "/v1/inventory", headers={"Idempotency-Key": "new-reamer"}, json=item
        ) as response:
            assert response.status == 200, await response.text()
    await change_bin(
        service,
        "install-reamer",
        "reamer",
        {"action": "install", "mount": {"machine_id": "mill", "slot": "T12"}},
    )
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.locator("#item-reamer")).to_be_visible()
    await page.get_by_role("link", name="Machines", exact=True).click()
    await page.get_by_role("link", name="Mill 01").click()
    search = page.get_by_role("searchbox", name="Find tool")
    for query in (
        "12",
        "t012",
        "p1",
        "pocket 1",
        "3801",
        "5409",
        "6.350 mm",
        "reamer 6.35mm",
    ):
        await search.fill(query)
        await expect(page.locator("[data-slot]:visible")).to_have_attribute(
            "data-slot", "T12"
        )
    for query in ("T1", "p12", "6mm"):
        await search.fill(query)
        await expect(page.locator("[data-slot]:visible")).to_have_count(0)


async def publish_catalog(service: str, revision: int = 0) -> bytes:
    payload = b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;"
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as session:
        files = []
        for label, name, body in (
            ("Manual", "care.pdf", b"%PDF-1.7\ncare\n%%EOF"),
            ("Manual", "setup.pdf", b"%PDF-1.7\nsetup\n%%EOF"),
            ("3D model", "example.step", payload),
        ):
            digest = hashlib.sha256(body).hexdigest()
            async with session.put(
                f"/v1/assets/{digest}",
                data=body,
                headers={
                    "Idempotency-Key": digest,
                    "Content-Type": "application/octet-stream",
                },
            ) as response:
                assert response.status == 200, await response.text()
                files.append(
                    {
                        "label": label,
                        "source": 0,
                        "name": name,
                        "file": await response.json(),
                        "scope": "part",
                    }
                )
        for item in ("bit", "taper", "vise"):
            product = await (await session.get(f"/v1/products/{item}")).json()
            measurements = []
            shanks: tuple[float, ...] = ()
            if item == "bit":
                measurements = [
                    {
                        "dimension": "cutting_diameter_mm",
                        "value": 6 + revision,
                        "source": 0,
                    },
                    {"dimension": "max_rpm", "value": 24000, "source": 0},
                    {"dimension": "shank_diameter_mm", "value": 6, "source": 0},
                ]
                shanks = (6,)
            elif item == "taper":
                shanks = (6.35, *range(20, 3, -1))
            elif item == "vise":
                measurements = [
                    {"dimension": "clamping_min_mm", "value": 0, "source": 0},
                    {"dimension": "clamping_max_mm", "value": 77, "source": 0},
                ]
            data = {
                "product": {
                    k: product[k]
                    for k in ("id", "name", "kind", "manufacturer", "part_number")
                },
                "sources": [
                    {
                        "authority": "manufacturer",
                        "title": "Example product data",
                        "part_number": product["part_number"],
                        "url": "https://example.org/product",
                        "retrieved_at": "2026-01-01T00:00:00Z",
                    }
                ],
                "profile": {
                    "measurements": measurements,
                    "connections": [
                        {
                            "side": "presents" if item == "bit" else "accepts",
                            "interface": {"system": "round_shank", "diameter_mm": size},
                            "source": 0,
                        }
                        for size in shanks
                    ],
                },
                "files": files if item == "bit" else files[-1:],
            }
            async with session.put(
                f"/v1/products/{item}/catalog",
                json=data,
                headers={
                    "If-Match": f'"{revision}"',
                    "Idempotency-Key": f"spec-{item}-{revision}",
                },
            ) as response:
                assert response.status == 200, await response.text()
    return payload


async def test_collet_sizes_leave_matches_in_reach(page: Page, service: str) -> None:
    await publish_catalog(service)
    await page.set_viewport_size({"width": 390, "height": 844})
    await embedded_panel(page)
    await page.get_by_role("link", name="ER32 collet chuck").click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_text("Specifications & files", exact=True).click()
    matches = dialog.get_by_text("Matching equipment", exact=True)
    await expect(matches).to_be_in_viewport(ratio=1)
    await expect(dialog.locator(".catalog > dl")).to_contain_text(
        "4, 5, 6, 6.35, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20"
    )
    await matches.click()
    mate = dialog.get_by_role("link", name="Carbide drill")
    await expect(mate).to_be_in_viewport(ratio=1)
    await expect(matches).to_be_in_viewport()
    await dialog.get_by_text("All specifications & sources").click()
    await expect(dialog.get_by_text("Ø6.35 mm shank", exact=True)).to_be_visible()


@pytest.mark.parametrize(
    "width,theme", [(320, "light"), (390, "dark"), (1280, "light")]
)
async def test_fit_specs_related_tools_and_verified_file(
    page: Page, service: str, width: int, theme: Literal["light", "dark"]
) -> None:
    payload = await publish_catalog(service)
    await page.set_viewport_size({"width": width, "height": 844})
    await page.emulate_media(color_scheme=theme)
    await embedded_panel(page)
    requests: list[str] = []
    page.on("request", lambda r: requests.append(r.url))
    panel = page.locator("#equipment-filters")
    if not await panel.evaluate("el=>el.open"):
        await panel.locator("summary").click()
    kind = panel.get_by_role("combobox", name="Find a fit")
    await kind.select_option("stock_mm")
    await panel.get_by_label("Stock width (mm)").fill("77")
    await expect(page.locator("[data-item]")).to_have_count(1)
    await expect(page.locator("[data-item]")).to_contain_text("Opening 0–77 mm")
    await kind.select_option("drill_mm")
    size = panel.get_by_label("Diameter (mm)")
    await size.fill("6")
    row = page.locator('[data-item="bit"]')
    await expect(row).to_contain_text("Cutting Ø6 mm")
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    path = folder / f"{width}-{theme}-catalog"
    await page.screenshot(path=f"{path}-fit.png", animations="disabled", full_page=True)
    finish = panel.get_by_role("button", name="Results (1)")
    await expect_touch_target(finish)
    if width == 390:
        await size.press("Enter")
    else:
        await finish.click()
    await expect(panel.locator("summary")).to_be_focused()
    await expect(size).to_be_hidden()
    await expect(row).to_be_in_viewport(ratio=1)
    await page.screenshot(path=f"{path}-results.png", animations="disabled")
    await row.click()
    dialog = page.get_by_role("dialog")
    await expect(dialog.get_by_role("heading", name="History")).to_be_visible()
    assert not any("/catalog" in u and "/fit" not in u for u in requests)
    await dialog.get_by_text("Specifications & files", exact=True).click()
    download = dialog.get_by_role("button", name="Save 3D model")
    await expect(download).to_be_visible()
    await expect_touch_target(download)
    assert not any("/v1/assets/" in u for u in requests)
    await dialog.get_by_text("Matching equipment", exact=True).click()
    mate = dialog.get_by_role("link", name="ER32 collet chuck")
    await expect(mate).to_contain_text("Ø6 mm shank")
    await dialog.locator(".catalog").evaluate("el=>el.scrollIntoView({block:'start'})")
    await page.screenshot(path=f"{path}-files.png", animations="disabled")
    assert await dialog.locator("#body").evaluate(
        "el=>el.scrollWidth<=el.clientWidth+1"
    )
    async with page.expect_download() as pending:
        await download.click()
    saved = await pending.value
    assert saved.suggested_filename == "example.step"
    file = await saved.path()
    assert await asyncio.to_thread(file.read_bytes) == payload
    extra = dialog.get_by_text("More files (2)", exact=True)
    await expect(dialog.get_by_role("button", name="Save Manual")).to_have_count(0)
    await extra.click()
    await expect(
        dialog.get_by_role("button", name="Save Manual · PDF · care.pdf")
    ).to_be_visible()
    await expect(
        dialog.get_by_role("button", name="Save Manual · PDF · setup.pdf")
    ).to_be_visible()
    await extra.click()
    await dialog.get_by_text("All specifications & sources").click()
    await expect(dialog.get_by_text("24000 rpm", exact=True)).to_be_visible()
    await mate.click()
    await expect(
        dialog.get_by_role("heading", name="ER32 collet chuck")
    ).to_be_visible()
    await page.keyboard.press("Escape")
    await expect(dialog).to_be_hidden()
    await page.locator("#clear").click()
    await expect(page.locator("[data-item]")).to_have_count(5)


async def test_compressed_model_checks_decoded_size_before_saving(
    page: Page, service: str
) -> None:
    payload = await publish_catalog(service)
    await embedded_panel(page)
    # Fetch exposes decoded bytes. Content-Length can be absent or refer to
    # the encoded representation, so deliver the second half on demand.
    await page.evaluate(
        """async () => {
         const original = window.fetch;
         window.fetch = async (...args) => {
           const result = await original(...args);
           if (!String(args[0]).includes('/v1/assets/')) return result;
           const model = new Uint8Array(await result.arrayBuffer());
           const middle = Math.floor(model.length / 2);
           const stream = new ReadableStream({
             start(controller) {
               controller.enqueue(model.subarray(0, middle));
               window.finishFile = (corrupt) => {
                 if (corrupt) controller.enqueue(new Uint8Array(model.length));
                 else controller.enqueue(model.subarray(middle));
                 controller.close();
               };
             }
           });
           return new Response(stream,{headers:{
             'Content-Encoding':'gzip',
             'X-Shop-File-Size':String(model.length),
             'Content-Type':'application/octet-stream',
           }});
         };
        }"""
    )
    await page.locator('[data-item="bit"]').click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_text("Specifications & files", exact=True).click()
    save = dialog.get_by_role("button", name="Save 3D model")
    percent = len(payload) // 2 * 100 // len(payload)
    halfway = dialog.get_by_text(f"Downloading · {percent}%")
    await save.click()
    await expect(halfway).to_be_visible()
    await page.evaluate("window.finishFile(true)")
    await expect(dialog.get_by_text("Download failed. Try again.")).to_be_visible()
    await save.click()
    await expect(halfway).to_be_visible()
    async with page.expect_download() as pending:
        await page.evaluate("window.finishFile(false)")
    path = await (await pending.value).path()
    assert await asyncio.to_thread(path.read_bytes) == payload


async def test_catalog_only_correction_invalidates_filter(
    page: Page, service: str
) -> None:
    await publish_catalog(service)
    panel = page.locator("#equipment-filters")
    if not await panel.evaluate("el=>el.open"):
        await panel.locator("summary").click()
    await panel.get_by_role("combobox", name="Find a fit").select_option("drill_mm")
    await panel.get_by_label("Diameter (mm)").fill("6")
    await expect(page.locator('[data-item="bit"]')).to_be_visible()
    await publish_catalog(service, 1)
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.get_by_text("No matching items")).to_be_visible()
    await panel.get_by_label("Diameter (mm)").fill("7")
    await expect(page.locator('[data-item="bit"]')).to_contain_text("Cutting Ø7 mm")


async def test_catalog_denial_clears_the_open_item(page: Page) -> None:
    await embedded_panel(page)
    await page.route(
        "**/v1/products/bit/catalog", lambda route: route.fulfill(status=403)
    )
    await page.locator('[data-item="bit"]').click()
    await page.get_by_text("Specifications & files", exact=True).click()
    await expect(page.get_by_role("dialog")).to_be_hidden()
    await expect(page.locator("[data-item]")).to_have_count(0)
    await expect(page.locator("#problem")).to_contain_text("permission")


def setup_scan() -> bytes:
    job = json.loads(Path("tests/support/example-cam.json").read_bytes())
    cutter, holder = job["components"]
    cutter.update(vendor="Example Tools", part_number="DR-06")
    holder["part_number"] = "H-120"
    return json.dumps(job).encode() + b"\n"


@pytest.mark.parametrize("width", [320, 390, 1280])
async def test_saved_setups_match_once_without_moving_stock(
    page: Page, service: str, width: int
) -> None:
    await page.set_viewport_size({"width": width, "height": 844})
    await embedded_panel(page)
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as client:
        before = await (await client.get("/v1/inventory")).json()
        await page.get_by_role("link", name="Setups", exact=True).click()
        await expect(page.get_by_text("No saved setups")).to_be_visible()
        panel = page.locator("#setups")
        dialog = page.get_by_role("dialog")
        for _ in range(2):
            await panel.get_by_role("button", name="Import scan").click()
            apply = dialog.get_by_role("button", name="Import scan")
            file = dialog.get_by_label("Scan file")
            await file.set_input_files(
                {"name": "bad.jsonl", "mimeType": "text/plain", "buffer": b"{bad"}
            )
            await expect(dialog.get_by_role("alert")).to_contain_text("Choose a .jsonl")
            await expect(apply).to_be_disabled()
            await file.set_input_files(
                {"name": "demo.jsonl", "mimeType": "text/plain", "buffer": setup_scan()}
            )
            await expect(dialog).to_contain_text("1 design · 1 setup · 2 operations")
            await apply.click()
            await expect(dialog).not_to_be_visible()
            await expect(panel.get_by_role("link", name="Latch plate")).to_have_count(1)
        await expect(
            panel.get_by_role("link", name="Review matches (1)")
        ).to_be_visible()
        await panel.get_by_role("searchbox").fill("DR06")
        await panel.get_by_role("link", name="Latch plate").click()
        await expect(page.locator("#notice")).to_be_empty()
        await expect(panel.get_by_text("Invalid path", exact=True)).to_be_visible()
        await expect(panel.get_by_text("Match holder", exact=True)).to_have_count(2)
        await panel.get_by_role("button", name="Check paths").click()
        await expect(panel.locator("summary.equipment-card")).to_have_count(1)
        await panel.get_by_role("button", name="All", exact=False).first.click()
        await panel.locator("#operation-10").press("Enter")
        match = panel.locator("#operation-10-holder")
        await match.scroll_into_view_if_needed()
        await expect_touch_target(match)
        await match.click()
        await expect(dialog).to_have_accessible_name("Match holder")
        await expect(dialog.get_by_text("Matching order codes")).to_be_visible()
        await dialog.get_by_role("button", name="ER32 collet chuck").click()
        await dialog.get_by_role("button", name="Save match").click()
        await expect(dialog).not_to_be_visible()
        await expect(match).to_have_text("Change match")
        await expect(match).to_be_focused()
        await expect(panel.get_by_text("Match holder", exact=True)).to_have_count(0)
        await expect(panel.locator("#operation-11")).to_contain_text(
            "ER32 collet chuck"
        )
        assert await page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        await panel.get_by_role("link", name="All setups").click()
        await expect(panel.get_by_role("searchbox")).to_have_value("DR06")
        await expect(
            panel.get_by_role("link", name="Review matches (0)")
        ).to_be_visible()
        index = await (await client.get("/v1/fusion/documents")).json()
        assert len(index["documents"]) == 1
        assert {m["state"] for m in index["components"]} == {"confirmed", "exact"}
        assert before == await (await client.get("/v1/inventory")).json()
        await page.get_by_role("link", name="Machines", exact=True).click()
        await page.get_by_role("link", name="Inventory", exact=True).click()
        await expect(page.get_by_role("link", name="Carbide drill")).to_be_visible()


async def test_denied_fusion_refresh_clears_private_designs(
    page: Page, service: str
) -> None:
    async with aiohttp.ClientSession(base_url=service) as client:
        async with client.post(
            "/v1/fusion/documents",
            json=json.loads(setup_scan()),
            headers={"Authorization": f"Bearer {TOKEN}", "Idempotency-Key": "demo"},
        ) as response:
            assert response.status == 200
    await embedded_panel(page)
    await page.get_by_role("link", name="Setups", exact=True).click()
    await page.get_by_role("link", name="Latch plate").click()
    await expect(page.locator("#operation-10")).to_be_visible()
    await page.route("**/v1/fusion/documents", lambda route: route.fulfill(status=403))
    await page.get_by_role("button", name="Refresh inventory").click()
    await expect(page.locator("#problem")).to_be_visible()
    await expect(page.locator("#views")).to_be_hidden()
    await expect(page.locator("#setups")).to_be_empty()
    await expect(page.get_by_text("Drill bolt circle", exact=False)).to_have_count(0)


async def seed_kit_holders(client: aiohttp.ClientSession) -> None:
    for code, name in [
        ("SET-1", "ER16 collet chuck set"),
        ("SET-2", "Mixed ER collet chuck and spindle tooling kit"),
    ]:
        kit = {
            "id": code,
            "kind": "tool_set",
            "name": name,
            "manufacturer": "Acme",
            "part_number": code,
        }
        response = await client.post(
            "/v1/inventory",
            json={
                "id": code,
                "product": kit,
                "quantity": 3,
                "details": {"location": "Rack C"},
            },
            headers={"Idempotency-Key": code},
        )
        assert response.status == 200, await response.text()
        source = {
            "authority": "manufacturer",
            "url": "https://example.org/set",
            "retrieved_at": "2026-01-01T00:00:00Z",
        }
        response = await client.put(
            f"/v1/products/{code}/catalog",
            headers={"Idempotency-Key": f"spec-{code}", "If-Match": '"0"'},
            json={
                "product": kit,
                "sources": [
                    {**source, "title": "Kit contents", "part_number": code},
                    {
                        **source,
                        "title": "Holder specifications",
                        "part_number": "CH-64",
                        "cross_reference": {
                            "inventory_part_number": code,
                            "basis": "Listed holder",
                        },
                    },
                ],
                "profile": {
                    "kit_holders": [
                        {"part_number": "CH-64", "gauge_length_mm": 64, "source": 1}
                    ]
                },
            },
        )
        assert response.status == 200, await response.text()
    job = json.loads(setup_scan())
    job["components"][1].update(
        vendor="Acme", part_number="CH-64", name="Old description, 80 mm gauge"
    )
    response = await client.post(
        "/v1/fusion/documents", json=job, headers={"Idempotency-Key": "kit-job"}
    )
    assert response.status == 200, await response.text()
    # Same order code, different saved geometry. Neither is a stock unit.
    job.update(file_id="demo:bracket", version_id="demo:bracket:1", name="Bracket")
    job["components"][1].update(shape="c" * 64)
    response = await client.post(
        "/v1/fusion/documents", json=job, headers={"Idempotency-Key": "kit-bracket"}
    )
    assert response.status == 200, await response.text()


@pytest.mark.parametrize("width", [320, 390, 1280])
@pytest.mark.parametrize("theme", ["light", "dark"])
async def test_kit_holder_is_one_model_not_a_spare(
    page: Page, service: str, width: int, theme: Literal["light", "dark"]
) -> None:
    await page.set_viewport_size({"width": width, "height": 844})
    await page.emulate_media(color_scheme=theme)
    folder = Path("artifacts/ui")
    await asyncio.to_thread(folder.mkdir, parents=True, exist_ok=True)
    path = folder / f"{width}-{theme}-kit"
    async with aiohttp.ClientSession(
        base_url=service, headers={"Authorization": f"Bearer {TOKEN}"}
    ) as client:
        await seed_kit_holders(client)
        before = await (await client.get("/v1/inventory")).json()
        if theme == "dark":
            await page.route(
                "**/v1/system",
                lambda r: r.fulfill(json={"version": "0.7.0", "access": "reader"}),
            )
        await embedded_panel(page)
        await page.get_by_role("link", name="Setups", exact=True).click()
        panel = page.locator("#setups")
        dialog = page.get_by_role("dialog")
        await panel.get_by_role("link", name="Review matches (0)").click()
        await expect(panel.get_by_text("Nothing left to match.")).to_be_visible()
        await panel.get_by_role("button", name="Kit matches").click()
        await panel.get_by_role("searchbox").fill("SET2")
        await expect(panel).to_contain_text(
            "1 part number · 2 Fusion definitions · Not stock counts"
        )
        rows = panel.get_by_role("link", name="Acme CH-64")
        await expect(rows).to_have_count(2)
        await expect(rows.filter(has_text="Bracket")).to_have_count(1)
        await expect(rows.filter(has_text="Latch plate")).to_have_count(1)
        row = rows.first
        await expect(row).to_contain_text("Kit match")
        await expect(row).to_contain_text("64 mm gauge")
        await expect(row).not_to_contain_text("80 mm gauge")
        await page.screenshot(path=f"{path}-list.png", animations="disabled")
        await panel.get_by_role("searchbox").fill("bracket CH64")
        await expect(rows).to_have_count(1)
        await expect(rows).to_contain_text("Bracket")
        await panel.get_by_role("link", name="All setups").click()
        await panel.get_by_role("searchbox").fill("SET1")
        await panel.get_by_role("link", name="Latch plate").click()
        await expect(panel.locator("#operation-10")).to_contain_text("Kit match")
        await expect(panel.locator("#operation-10")).to_contain_text("Acme CH-64")
        await expect(panel.locator("#operation-10")).not_to_contain_text("80 mm gauge")
        await panel.locator("#operation-10").press("Enter")
        view = panel.get_by_role("link", name="View kits", exact=True)
        await view.scroll_into_view_if_needed()
        await expect_touch_target(view)
        await view.press("Enter")
        await expect(dialog).to_have_accessible_name("Kit holder")
        await expect(
            dialog.get_by_role("heading", name="Acme CH-64 · 64 mm gauge")
        ).to_be_visible()
        await expect(dialog).to_contain_text(
            "Fusion label: Old description, 80 mm gauge"
        )
        await expect(dialog).to_contain_text("No loose spare is counted")
        await expect(dialog.get_by_role("link", name="Rack C")).to_have_count(2)
        await expect(dialog.get_by_role("button", name="Save match")).to_have_count(0)
        assert await page.evaluate("document.documentElement.scrollWidth <= innerWidth")
        await page.screenshot(path=f"{path}-detail.png", animations="disabled")
        change = dialog.get_by_text("Change match", exact=True)
        if theme == "dark":
            await expect(change).to_have_count(0)
        else:
            await change.press("Enter")
            await expect(
                dialog.get_by_role("button", name="Leave unmatched")
            ).to_be_visible()
        await page.keyboard.press("Escape")
        await expect(view).to_be_focused()
        await view.press("Enter")
        kit = dialog.get_by_role("link", name="ER16 collet chuck set")
        await kit.scroll_into_view_if_needed()
        await expect_touch_target(kit)
        await kit.press("Enter")
        await dialog.get_by_text("Specifications & files", exact=True).click()
        await dialog.get_by_text("All specifications & sources").click()
        await expect(dialog.get_by_text("64 mm gauge", exact=True)).to_be_visible()
        assert before == await (await client.get("/v1/inventory")).json()
