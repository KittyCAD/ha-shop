"""A real HA Core, HTTP client and Rust backend. No test double for the stock API."""

import asyncio
import gzip
import hashlib
import json
import os
from collections.abc import AsyncIterator
from datetime import UTC, datetime, timedelta
from pathlib import Path
from types import SimpleNamespace

import aiohttp
import pytest
from homeassistant.auth.const import GROUP_ID_READ_ONLY, GROUP_ID_USER
from homeassistant.auth.providers import AuthProvider
from homeassistant.components import frontend
from homeassistant.config_entries import (
    SOURCE_HASSIO,
    SOURCE_USER,
    ConfigEntryState,
    ConfigFlowResult,
)
from homeassistant.core import Context, HomeAssistant
from homeassistant.data_entry_flow import FlowResultType
from homeassistant.exceptions import ServiceValidationError
from homeassistant.helpers.service_info.hassio import HassioServiceInfo
from homeassistant.helpers.typing import ConfigType
from homeassistant.setup import async_setup_component
from pytest_homeassistant.common import MockConfigEntry, MockUser
from pytest_homeassistant.typing import ClientSessionGenerator

from custom_components.ha_shop import client as shop_client
from custom_components.ha_shop._app_kit.version import LOADED_VERSION
from custom_components.ha_shop.client import ShopError, Summary
from custom_components.ha_shop.const import DOMAIN, PANEL
from custom_components.ha_shop.coordinator import ShopEntry
from custom_components.ha_shop.diagnostics import async_get_config_entry_diagnostics

pytestmark = pytest.mark.usefixtures("enable_custom_integrations", "socket_enabled")
TOKEN = "test-bridge-credential-not-an-actual-secret"
PREFIX = "/api/ha_shop/v1"
DRILL = {
    "id": "bit",
    "product": {
        "id": "bit",
        "name": "Sample drill",
        "kind": "drill",
        "part_number": "DR-4",
    },
    "quantity": 2,
}


@pytest.fixture(autouse=True)
async def frontend_registry(
    hass: HomeAssistant, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Set up Core without needing HA's production frontend wheel."""
    assert await async_setup_component(hass, "homeassistant", {})

    async def setup(hass: HomeAssistant, config: ConfigType) -> bool:
        hass.data[frontend.DATA_EXTRA_MODULE_URL] = frontend.UrlManager(
            lambda change, url: None, []
        )
        return True

    monkeypatch.setattr(frontend, "async_setup", setup)


@pytest.fixture
async def backend(tmp_path: Path, unused_tcp_port: int) -> AsyncIterator[str]:
    key = tmp_path / "bridge"
    await asyncio.to_thread(key.write_text, TOKEN)
    origin = f"http://127.0.0.1:{unused_tcp_port}"
    server = await asyncio.create_subprocess_exec(
        os.environ.get("SHOP_TEST_SERVER", "target/debug/shop-server"),
        "--bind",
        f"127.0.0.1:{unused_tcp_port}",
        "--database",
        str(tmp_path / "shop.db"),
        "--bridge-token-file",
        str(key),
        env={
            k: v
            for k, v in os.environ.items()
            if not k.startswith(("SHOP_", "SUPERVISOR_"))
        },
    )
    try:
        async with aiohttp.ClientSession() as session:
            async with asyncio.timeout(10):
                while True:
                    try:
                        async with session.get(origin + "/health") as reply:
                            assert await reply.json() == "ok"
                            break
                    except aiohttp.ClientError:
                        assert server.returncode is None
                        await asyncio.sleep(0.03)
        yield origin
    finally:
        if server.returncode is None:
            server.terminate()
        await server.wait()


@pytest.fixture
async def entry(hass: HomeAssistant, backend: str) -> ShopEntry:
    entry = MockConfigEntry(
        domain=DOMAIN, data={"backend_url": backend, "token": TOKEN}
    )
    entry.add_to_hass(hass)
    assert await hass.config_entries.async_setup(entry.entry_id)
    await hass.async_block_till_done()
    return entry


async def identity(hass: HomeAssistant, group_id: str) -> tuple[MockUser, str]:
    group = await hass.auth.async_get_group(group_id)
    assert group
    user = MockUser(groups=[group]).add_to_hass(hass)
    refresh = await hass.auth.async_create_refresh_token(
        user, client_id="https://example.invalid"
    )
    return user, hass.auth.async_create_access_token(refresh)


async def test_panel_operator_permissions_etag_and_private_history(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
) -> None:
    user, token = await identity(hass, GROUP_ID_USER)
    assert not user.is_admin
    auth = await hass_client(token)
    panels = hass.data[frontend.DATA_PANELS]
    assert panels[PANEL].sidebar_title == "Shop"
    anon = await hass_client(None)
    assert (await anon.get(f"{PREFIX}/inventory")).status == 401
    response = await auth.post(
        f"{PREFIX}/inventory",
        json=DRILL,
        headers={"Idempotency-Key": "seed", "X-Shop-Actor": "ha:forged"},
    )
    assert response.status == 200, await response.text()
    assert response.headers["ETag"] == '"1"'
    assert response.headers["Cache-Control"] == "no-store"
    assert TOKEN not in await response.text()
    response = await auth.get(f"{PREFIX}/inventory?kind=drill&search=sample")
    assert (await response.json())["items"][0]["id"] == "bit"
    response = await auth.get(f"{PREFIX}/changes?after=0")
    assert (await response.json())["events"][0]["actor"] == "ha:" + hashlib.sha256(
        user.id.encode()
    ).hexdigest()
    change = {"change": {"action": "break"}, "note": "Chipped"}
    route = f"{PREFIX}/inventory/bit/events"
    assert (
        await auth.post(route, json=change, headers={"Idempotency-Key": "bad"})
    ).status == 428
    for _ in range(2):
        response = await auth.post(
            route,
            json=change,
            headers={
                "Idempotency-Key": "change",
                "If-Match": '"1"',
                "X-Shop-Revision-Source": "bridge",
            },
        )
        assert response.status == 200
        assert response.headers["ETag"] == '"2"'
    # A proxy caller cannot label its own revision as a bridge lookup.
    assert (
        await auth.post(
            route,
            json=change,
            headers={
                "Idempotency-Key": "change",
                "If-Match": '"2"',
                "X-Shop-Revision-Source": "bridge",
            },
        )
    ).status == 409
    assert (
        await auth.post(
            route, json=change, headers={"Idempotency-Key": "stale", "If-Match": '"1"'}
        )
    ).status == 412
    await entry.runtime_data.async_refresh()
    assert entry.runtime_data.data.broken == 1
    states = hass.states.async_all("sensor")
    assert len(states) == 7
    assert "Chipped" not in repr(states) and "Sample drill" not in repr(states)
    diagnostics = await async_get_config_entry_diagnostics(hass, entry)
    assert diagnostics == {
        "service_version": LOADED_VERSION,
        "companion_version": LOADED_VERSION,
        "available": True,
    }
    assert await hass.config_entries.async_unload(entry.entry_id)
    assert PANEL not in panels
    assert (await auth.get(f"{PREFIX}/inventory")).status == 503


async def test_bridge_does_not_proxy_unlisted_routes_or_grant_writes_to_readers(
    hass: HomeAssistant,
    hass_client: ClientSessionGenerator,
    entry: ShopEntry,
    local_auth: AuthProvider,
) -> None:
    _, token = await identity(hass, GROUP_ID_READ_ONLY)
    client = await hass_client(token)
    assert (await (await client.get(f"{PREFIX}/system")).json())["access"] == "reader"
    assert (await client.get(f"{PREFIX}/inventory")).status == 200
    assert (
        await client.post(
            f"{PREFIX}/inventory", json=DRILL, headers={"Idempotency-Key": "new"}
        )
    ).status == 403
    assert (await client.post(f"{PREFIX}/imports/preview", json={})).status == 403
    assert (await client.post(f"{PREFIX}/imports/check", json={})).status == 403
    assert (
        await client.get(f"{PREFIX}/inventory?url=https://example.invalid")
    ).status == 400
    assert (await client.get(f"{PREFIX}/inventory?kind=drill&kind=vise")).status == 400
    assert (await client.get(f"{PREFIX}/inventory/abc/unknown")).status == 404
    assert (await client.get(f"{PREFIX}/http://example.invalid")).status == 404
    assert (await client.post(f"{PREFIX}/changes", json={})).status == 405
    assert entry.runtime_data.data.records == 0


async def test_service_requires_a_person_and_honors_placement_and_revision(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
) -> None:
    user, token = await identity(hass, GROUP_ID_USER)
    client = await hass_client(token)
    assert (
        await client.post(
            f"{PREFIX}/inventory", json=DRILL, headers={"Idempotency-Key": "seed"}
        )
    ).status == 200

    async def report(context: Context, **options: object) -> None:
        await hass.services.async_call(
            DOMAIN,
            "report_broken",
            {"item_id": "bit", **options},
            blocking=True,
            context=context,
        )

    with pytest.raises(ServiceValidationError):
        await report(Context())
    with pytest.raises(ServiceValidationError):
        await report(Context(user_id=user.id), machine_id="mill")
    with pytest.raises(ServiceValidationError):
        await report(Context(user_id=user.id), unslotted=True)
    with pytest.raises(ServiceValidationError):
        await report(
            Context(user_id=user.id), machine_id="mill", slot="T4", unslotted=True
        )
    await report(Context(user_id=user.id), note="Broken tip")
    with pytest.raises(ServiceValidationError):
        await report(Context(user_id=user.id), revision=1)
    await entry.runtime_data.async_refresh()
    assert entry.runtime_data.data.broken == 1
    assert entry.runtime_data.data.available == 1


async def test_yaml_sidecar_setup_and_reload_do_not_persist_the_ephemeral_key(
    hass: HomeAssistant, backend: str, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.setattr(shop_client, "SIDECAR_CREDENTIAL", tmp_path / "bridge")
    monkeypatch.setattr(shop_client, "SIDECAR_ORIGIN", backend)
    assert await async_setup_component(hass, DOMAIN, {DOMAIN: {"sidecar": True}})
    await hass.async_block_till_done()
    [entry] = hass.config_entries.async_entries(DOMAIN)
    assert dict(entry.data) == {"sidecar": True}
    assert entry.runtime_data.data.version == LOADED_VERSION
    assert await hass.config_entries.async_reload(entry.entry_id)
    await hass.async_block_till_done()
    assert len(hass.config_entries.async_entries(DOMAIN)) == 1
    assert PANEL in hass.data[frontend.DATA_PANELS]


async def test_supervisor_confirm_before_using_discovery(
    hass: HomeAssistant, backend: str
) -> None:
    result = await hass.config_entries.flow.async_init(
        DOMAIN,
        context={"source": SOURCE_HASSIO},
        data=HassioServiceInfo(
            name="Shop",
            slug="test_ha_shop",
            uuid="8fb07429-e3e0-4d3a-9396-d4ad556327a7",
            config={"backend_url": backend, "token": TOKEN},
        ),
    )
    assert result["type"] == FlowResultType.FORM
    assert result["step_id"] == "hassio_confirm"
    assert TOKEN not in str(result)
    result = await hass.config_entries.flow.async_configure(result["flow_id"], {})
    assert result["type"] == FlowResultType.CREATE_ENTRY
    await hass.async_block_till_done()
    assert result["result"].runtime_data.data.records == 0


async def test_manual_pairing_rejects_bad_origin_and_bad_credential(
    hass: HomeAssistant, backend: str
) -> None:
    result = await hass.config_entries.flow.async_init(
        DOMAIN, context={"source": SOURCE_USER}
    )
    result = await hass.config_entries.flow.async_configure(
        result["flow_id"], {"next_step_id": "standalone"}
    )

    async def configure(origin: str, token: str) -> ConfigFlowResult:
        return await hass.config_entries.flow.async_configure(
            result["flow_id"], {"backend_url": origin, "token": token}
        )

    assert (await configure(backend + "/wrong", TOKEN))["errors"] == {
        "backend_url": "invalid_url"
    }
    assert (await configure(backend, TOKEN + "bad"))["errors"] == {
        "base": "invalid_auth"
    }
    assert (await configure(backend, TOKEN))["type"] == FlowResultType.CREATE_ENTRY
    await hass.async_block_till_done()


@pytest.mark.parametrize("invalid", [None, True, -1, 0.5, "0"])
def test_invalid_summary_cannot_be_interpreted_as_zero(invalid: object) -> None:
    data = json.loads(
        '{"version":"0.1.0","available":1,"broken":0,"low_stock":0,"reorder_requests":0,"mounted":0,"needs_count":0,"records":1}'
    )
    data["available"] = invalid
    with pytest.raises(ShopError):
        Summary.parse(data)


@pytest.fixture
def haas_source(
    hass: HomeAssistant, monkeypatch: pytest.MonkeyPatch
) -> SimpleNamespace:
    machine = SimpleNamespace(
        id="mill",
        name="Sample mill",
        model="VMC",
        available=True,
        last_seen=datetime.now(UTC),
        serial_number="do-not-relay",
        events=["do-not-relay"],
        tools={
            "table_kind": "mill",
            "station_count": 20,
            "raw_slot_count": 1,
            "unassigned_tool_count": 0,
            "tools": [
                {
                    "tool_id": "04",
                    "pocket": 0,
                    "state": "active",
                    "tool_type": "drill",
                    "details": ["do-not-relay"],
                }
            ],
        },
    )
    runtime = SimpleNamespace(
        last_update_success=True, data=SimpleNamespace(machines={"mill": machine})
    )
    source = SimpleNamespace(state=ConfigEntryState.LOADED, runtime_data=runtime)
    original = hass.config_entries.async_entries

    def entries(domain: str | None = None, **kwargs: object) -> list[object]:
        if domain == "haas_stats":
            return [source]
        return list(original(domain))

    monkeypatch.setattr(hass.config_entries, "async_entries", entries)
    return runtime


async def test_read_only_haas_feed_and_broken_slot(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
    haas_source: SimpleNamespace,
) -> None:
    await entry.runtime_data.async_refresh()
    user, token = await identity(hass, GROUP_ID_USER)
    client = await hass_client(token)
    fleet = await (await client.get(f"{PREFIX}/machines")).json()
    assert fleet["machines"][0]["tools"][0]["slot"] == "T4"
    assert "do-not-relay" not in json.dumps(fleet)
    assert (await client.post(f"{PREFIX}/machines", json={})).status == 405
    assert (await client.post(f"{PREFIX}/internal/haas", json={})).status == 404
    assert (
        await client.post(
            f"{PREFIX}/inventory", json=DRILL, headers={"Idempotency-Key": "create-bit"}
        )
    ).status == 200
    position = {"machine_id": "mill", "slot": "T4"}
    assert (
        await client.post(
            f"{PREFIX}/inventory/bit/events",
            json={"change": {"action": "install", "mount": position}},
            headers={"Idempotency-Key": "install", "If-Match": '"1"'},
        )
    ).status == 200
    tools = await (await client.get(f"{PREFIX}/machines/mill/tools")).json()
    assert tools["paired"][0]["id"] == "bit"
    batch = {
        "lines": [
            {
                "source_key": "c" * 64,
                "name": "Fixture collet",
                "kind": "collet",
                "quantity": 4,
            }
        ]
    }
    preview = await (await client.post(f"{PREFIX}/imports/preview", json=batch)).json()
    intake = await client.post(
        f"{PREFIX}/imports",
        json={"batch": batch, "review": preview["review"]},
        headers={"Idempotency-Key": "chuck"},
    )
    holder = (await intake.json())["lines"][0]["item_id"]
    paired = await client.post(
        f"{PREFIX}/inventory/{holder}/events",
        json={
            "change": {"action": "install", "mount": position},
            "expected_tool": {"tool_type": "drill"},
        },
        headers={"Idempotency-Key": "holder-on-mill", "If-Match": '"1"'},
    )
    assert paired.status == 200
    confirmed = await paired.json()
    assert confirmed["stock"]["available"] == 3
    assert not confirmed["stock"]["needs_count"] and confirmed["stock"]["pending"] == 0
    extra = await client.post(
        f"{PREFIX}/inventory/bit/events",
        json={
            "change": {"action": "already_installed", "mount": {"machine_id": "mill"}}
        },
        headers={"Idempotency-Key": "extra-bit", "If-Match": '"2"'},
    )
    assert extra.status == 200
    await hass.async_block_till_done()
    haas_source.last_update_success = False
    await entry.runtime_data.async_refresh()
    fleet = await (await client.get(f"{PREFIX}/machines")).json()
    assert fleet["status"] == "unavailable" and fleet["machines"][0]["tools"] is None
    context = Context(user_id=user.id)
    await hass.services.async_call(
        DOMAIN,
        "report_broken",
        {"item_id": "bit", **position},
        blocking=True,
        context=context,
    )
    bit = await (await client.get(f"{PREFIX}/inventory/bit")).json()
    assert (
        bit["mounts"] == [] and bit["stock"]["broken"] == bit["stock"]["available"] == 1
    )
    still_mounted = await (await client.get(f"{PREFIX}/inventory/{holder}")).json()
    assert still_mounted == confirmed
    assert bit["unslotted"] == ["mill"]
    await hass.services.async_call(
        DOMAIN,
        "report_broken",
        {"item_id": "bit", "machine_id": "mill", "unslotted": True},
        blocking=True,
        context=context,
    )
    bit = await (await client.get(f"{PREFIX}/inventory/bit")).json()
    assert bit["unslotted"] == []
    assert bit["stock"]["available"] == 1 and bit["stock"]["broken"] == 2


async def test_script_can_break_different_pieces_in_one_ha_context(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
) -> None:
    user, token = await identity(hass, GROUP_ID_USER)
    client = await hass_client(token)
    context = Context(user_id=user.id)
    for item in ["one", "two"]:
        assert (
            await client.post(
                f"{PREFIX}/inventory",
                json={**DRILL, "id": item},
                headers={"Idempotency-Key": item},
            )
        ).status == 200
        for _ in range(2):
            await hass.services.async_call(
                DOMAIN,
                "report_broken",
                {"item_id": item, "revision": 1},
                blocking=True,
                context=context,
            )
        saved = await (await client.get(f"{PREFIX}/inventory/{item}")).json()
        assert saved["stock"]["broken"] == 1
        assert saved["stock"]["available"] == 1


@pytest.mark.parametrize("revision", [None, 1])
async def test_service_replay_after_a_later_edit(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
    revision: int | None,
) -> None:
    user, token = await identity(hass, GROUP_ID_USER)
    client = await hass_client(token)
    response = await client.post(
        f"{PREFIX}/inventory", json=DRILL, headers={"Idempotency-Key": "seed"}
    )
    assert response.status == 200
    ctx = Context(user_id=user.id)

    async def report(**changes: object) -> None:
        data: dict[str, object] = {"item_id": "bit", "note": "Tip"}
        if revision is not None:
            data["revision"] = revision
        await hass.services.async_call(
            DOMAIN,
            "report_broken",
            {**data, **changes},
            blocking=True,
            context=Context(user_id=user.id, id=ctx.id),
        )

    await report()
    reply = await client.post(
        f"{PREFIX}/inventory/bit/events",
        json={"change": {"action": "receive", "quantity": 2}},
        headers={"Idempotency-Key": "delivery", "If-Match": '"2"'},
    )
    assert reply.status == 200
    await report()
    with pytest.raises(ServiceValidationError):
        await report(note="Different request")
    with pytest.raises(ServiceValidationError):
        await report(revision=3)
    saved = await (await client.get(f"{PREFIX}/inventory/bit")).json()
    assert saved["revision"] == 3
    assert saved["stock"]["broken"] == 1 and saved["stock"]["available"] == 3


async def test_old_haas_observation_does_not_become_live_on_refresh(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
    haas_source: SimpleNamespace,
) -> None:
    _, token = await identity(hass, GROUP_ID_USER)
    client = await hass_client(token)
    now = datetime.now(UTC)
    for seen, fresh in [
        (now - timedelta(minutes=4), False),
        (None, False),
        (now, True),
    ]:
        haas_source.data.machines["mill"].last_seen = seen
        await entry.runtime_data.async_refresh()
        fleet = await (await client.get(f"{PREFIX}/machines")).json()
        assert fleet["status"] == "current"
        [report] = fleet["machines"]
        assert report["id"] == "mill"
        assert "last_seen" not in report
        assert report["available"] is fresh
        assert report["table_complete"] is fresh
        assert (report["tools"] is not None) is fresh


async def test_catalog_streaming_uses_real_roles_and_separate_revision(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
    tmp_path: Path,
) -> None:
    user, token = await identity(hass, GROUP_ID_USER)
    _, read_token = await identity(hass, GROUP_ID_READ_ONLY)
    operator = await hass_client(token)
    reader = await hass_client(read_token)
    anon = await hass_client(None)
    created = await operator.post(
        f"{PREFIX}/inventory", json=DRILL, headers={"Idempotency-Key": "init"}
    )
    assert created.status == 200
    product = (await created.json())["product"]
    route = f"{PREFIX}/products/bit/catalog"
    fresh = await reader.get(route)
    assert fresh.headers["ETag"] == '"0"'
    assert (await fresh.json())["entry"] is None
    payload = b"ISO-10303-21;\n" + b" " * (2 * 1024 * 1024) + b"END-ISO-10303-21;"
    digest = hashlib.sha256(payload).hexdigest()
    path = f"{PREFIX}/assets/{digest}"
    headers = {"Idempotency-Key": digest, "Content-Type": "application/octet-stream"}
    assert (await anon.get(path)).status == 401
    assert (await reader.put(path, data=b"file", headers=headers)).status == 403
    assert (await operator.put(path, data=b"file")).status == 400
    assert (await operator.put(path, data=b"file", headers=headers)).status == 400
    assert (await operator.get(path + "?url=elsewhere")).status == 400
    assert (await operator.get(path + "a")).status == 404
    result = await operator.put(path, data=payload, headers=headers)
    assert result.status == 200, await result.text()
    descriptor = await result.json()
    assert descriptor == {"format": "step", "sha256": digest, "bytes": len(payload)}
    assert (await reader.get(path)).status == 404
    assert (await reader.get(path, headers={"If-None-Match": "*"})).status == 404
    body = {
        "product": {
            k: product[k] for k in ("id", "name", "kind", "manufacturer", "part_number")
        },
        "sources": [
            {
                "authority": "manufacturer",
                "title": "Example tool",
                "part_number": "DR-4",
                "url": "https://example.org/drill",
                "retrieved_at": "2026-03-03T00:00:00Z",
            }
        ],
        "profile": {
            "measurements": [
                {"dimension": "cutting_diameter_mm", "value": 4.25, "source": 0}
            ]
        },
        "files": [
            {
                "label": "Model",
                "name": "tool.step",
                "scope": "part",
                "source": 0,
                "file": descriptor,
            }
        ],
    }
    publish = {
        "Idempotency-Key": "version",
        "If-Match": '"0"',
        "X-Shop-Actor": "ha:forged",
    }
    assert (await reader.put(route, json=body, headers=publish)).status == 403
    for _ in range(2):
        saved = await operator.put(route, json=body, headers=publish)
        assert saved.status == 200, await saved.text()
        assert (await saved.json())["revision"] == 1
    read = await reader.get(route)
    assert read.headers["ETag"] == '"1"'
    assert (await read.json())["entry"]["actor"] == "ha:" + hashlib.sha256(
        user.id.encode()
    ).hexdigest()
    assert (await reader.get(f"{PREFIX}/inventory/bit")).headers["ETag"] == '"1"'
    fit = await reader.get(f"{PREFIX}/catalog/fit?drill_mm=4.25")
    assert (await fit.json())["candidates"][0]["available"] == 2
    assert (
        await reader.get(f"{PREFIX}/catalog/fit?drill_mm=4&drill_mm=5")
    ).status == 400
    history = await reader.get(f"{PREFIX}/catalog/changes?after=0")
    assert len((await history.json())["entries"]) == 1
    response = await reader.get(path, headers={"Accept-Encoding": "identity"})
    assert response.content_length == len(payload)
    assert response.headers["Cache-Control"] == "no-store"
    assert response.headers["Content-Disposition"].startswith("attachment;")
    assert response.headers["X-Content-Type-Options"] == "nosniff"
    assert await response.read() == payload
    validator = f'"{digest}"'
    assert response.headers.get("ETag") == validator
    assert response.headers["Accept-Ranges"] == "bytes"
    repeat = {"If-None-Match": validator}
    assert (await anon.get(path, headers=repeat)).status == 401
    cached = await reader.get(path, headers=repeat)
    assert cached.status == 304
    assert cached.headers["Cache-Control"] == "no-store"
    assert cached.headers["ETag"] == validator
    assert not await cached.read()
    offset = len(payload) - 1024
    partial = await reader.get(
        path, headers={"Range": f"bytes={offset}-", "If-Range": validator}
    )
    assert partial.status == 206
    assert partial.headers["Content-Range"] == (
        f"bytes {offset}-{len(payload) - 1}/{len(payload)}"
    )
    assert partial.content_length == 1024
    assert await partial.read() == payload[offset:]
    restarted = await reader.get(
        path, headers={"Range": "bytes=128-", "If-Range": '"other"'}
    )
    assert restarted.status == 200
    assert "Content-Encoding" not in restarted.headers
    assert await restarted.read() == payload
    invalid = await reader.get(path, headers={"Range": f"bytes={len(payload)}-"})
    assert invalid.status == 416
    assert invalid.headers["Content-Range"] == f"bytes */{len(payload)}"
    assert not await invalid.read()
    zipped = await reader.get(
        route, headers={"Accept-Encoding": "gzip"}, auto_decompress=False
    )
    assert zipped.headers.get("Content-Encoding") == "gzip"
    assert "accept-encoding" in zipped.headers["Vary"].lower()
    assert json.loads(gzip.decompress(await zipped.read())) == await read.json()
    compressed = await reader.get(
        path, headers={"Accept-Encoding": "br, gzip"}, auto_decompress=False
    )
    assert compressed.headers.get("Content-Encoding") == "gzip"
    assert "accept-encoding" in compressed.headers["Vary"].lower()
    assert compressed.headers["X-Shop-File-Size"] == str(len(payload))
    assert compressed.headers["ETag"] == f"W/{validator}"
    encoded = await compressed.read()
    assert len(encoded) < len(payload) // 10
    assert gzip.decompress(encoded) == payload
    reuse = await reader.get(
        path, headers={"If-None-Match": compressed.headers["ETag"]}
    )
    assert reuse.status == 304
    assert not await reuse.read()
    refused = await reader.get(path, headers={"Accept-Encoding": "gzip;q=0, *"})
    assert "Content-Encoding" not in refused.headers
    assert await refused.read() == payload
    # Use the real CLI: a decoder must not compare the compressed length
    # with the length in the catalog, or save the encoded representation.
    model = tmp_path / "saved.step"
    cli = Path(os.environ.get("SHOP_TEST_SERVER", "target/debug/shop-server"))
    process = await asyncio.create_subprocess_exec(
        str(cli.with_name("ha-shop")),
        "--transport",
        "home-assistant",
        "catalog",
        "download",
        digest,
        "--output",
        str(model),
        env={
            "HOME_ASSISTANT_URL": str(reader.make_url("/").origin()),
            "HOME_ASSISTANT_TOKEN": read_token,
        },
        stdout=asyncio.subprocess.PIPE,
    )
    stdout, _ = await process.communicate()
    assert process.returncode == 0
    assert json.loads(stdout) == descriptor
    assert await asyncio.to_thread(model.read_bytes) == payload


async def test_fusion_reader_and_operator_do_not_change_inventory(
    hass: HomeAssistant,
    entry: ShopEntry,
    hass_client: ClientSessionGenerator,
    local_auth: AuthProvider,
) -> None:
    user, token = await identity(hass, GROUP_ID_USER)
    _, read = await identity(hass, GROUP_ID_READ_ONLY)
    operator = await hass_client(token)
    reader = await hass_client(read)
    anonymous = await hass_client(None)
    job = json.loads(
        (Path(__file__).parents[1] / "tests/support/example-cam.json").read_text()
    )
    route = f"{PREFIX}/fusion/documents"
    assert (await anonymous.get(route)).status == 401
    assert (await reader.post(route, json=job)).status == 403
    assert (await operator.post(route, json=job)).status == 400
    assert (await operator.get(route + "?url=other")).status == 400
    created = await operator.post(
        f"{PREFIX}/inventory", json=DRILL, headers={"Idempotency-Key": "drill"}
    )
    product = (await created.json())["product"]
    before = await (await reader.get(f"{PREFIX}/inventory")).json()
    headers = {"Idempotency-Key": "scan"}
    for _ in range(2):
        saved = await operator.post(route, json=job, headers=headers)
        assert saved.status == 200, await saved.text()
    response = await reader.get(route)
    assert response.headers["Cache-Control"] == "no-store"
    index = await response.json()
    (card,) = index["documents"]
    assert card["actor"] == "ha:" + hashlib.sha256(user.id.encode()).hexdigest()
    detail = f"{route}/{card['summary']['id']}"
    assert (await reader.get(detail + "?version=1&version=2")).status == 400
    saved_doc = await (await reader.get(detail + "?version=1")).json()
    assert saved_doc["document"]["programs"] == job["programs"]
    part = saved_doc["matches"][0]
    match = f"{PREFIX}/fusion/components/{part['id']}/match"
    choice = {
        "action": "link",
        "product": {
            k: product[k] for k in ("id", "kind", "name", "part_number", "manufacturer")
        },
    }
    assert (await reader.put(match, json=choice)).status == 403
    assert (await operator.put(match, json=choice, headers=headers)).status == 428
    headers = {"If-Match": '"0"', "Idempotency-Key": "choose"}
    for _ in range(2):
        decision = await operator.put(match, json=choice, headers=headers)
        assert decision.status == 200, await decision.text()
        assert (await decision.json())["revision"] == 1
    headers["Idempotency-Key"] = "stale"
    assert (await operator.put(match, json=choice, headers=headers)).status == 412
    response = await reader.get(detail)
    assert (await response.json())["matches"][0]["state"] == "confirmed"
    assert (await (await reader.get(f"{PREFIX}/inventory")).json()) == before
    assert (await reader.get(f"{PREFIX}/fusion/private")).status == 404
