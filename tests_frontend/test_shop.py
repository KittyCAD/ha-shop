"""Run the released UI on regular Google Chrome and a real, temporary service."""

import asyncio
import os
from collections.abc import AsyncIterator
from pathlib import Path
from typing import Literal

import aiohttp
import pytest
from playwright.async_api import Page, async_playwright, expect

pytestmark = [
    pytest.mark.usefixtures("socket_enabled"),
    pytest.mark.skipif(
        os.getenv("GITHUB_ACTIONS") != "true",
        reason="Browser release checks use Google Chrome on the hosted runner.",
    ),
]
TOKEN = "fictional-inventory-operator-fixture-only"


@pytest.fixture
async def service(tmp_path: Path, unused_tcp_port: int) -> AsyncIterator[str]:
    origin = f"http://127.0.0.1:{unused_tcp_port}"
    child = await asyncio.create_subprocess_exec(
        "target/debug/shop-server",
        "--bind",
        f"127.0.0.1:{unused_tcp_port}",
        "--database",
        str(tmp_path / "shop.db"),
        env={"SHOP_TOKEN": TOKEN},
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
                            break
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
                ("mill", "machine", "Mill 01", "Acme", "VMC-1", "Shop floor", 1),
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
            ]:
                async with session.post(
                    f"/v1/inventory/{key}/events",
                    headers={"Idempotency-Key": f"act-{key}", "If-Match": '"1"'},
                    json={"change": action},
                ) as response:
                    assert response.status == 200
            batch = {
                "lines": [
                    {
                        "source_key": "a" * 64,
                        "name": "Spot drill, 3 mm",
                        "kind": "spot_drill",
                        "quantity": 5,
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
    for selector in ("header", ".tools", ".record"):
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
    await page.get_by_role("button", name="Needs count").click()
    await page.get_by_role("link", name="Spot drill").click()
    await page.get_by_role("button", name="Confirm count").click()
    await page.get_by_label("Usable spares counted").fill("3")
    await page.get_by_role("button", name="Save count").click()
    await expect(page.get_by_text("No matching items")).to_be_visible()
    await page.get_by_role("button", name="Clear filters").click()
    await expect(page.locator('[data-item^="ramp-"] .free strong')).to_have_text("3")


async def test_manual_entry_deep_link_and_session_isolation(page: Page) -> None:
    await page.get_by_role("button", name="Add item").click()
    dialog = page.get_by_role("dialog")
    await dialog.get_by_label("Name", exact=True).fill("Sample drill <b>titanium</b>")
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
