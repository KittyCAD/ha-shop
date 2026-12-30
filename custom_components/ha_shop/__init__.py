"""Expose Shop as a native HA panel and a single aggregate inventory device."""

from pathlib import Path

import probatio as vol
from homeassistant.components import frontend, panel_custom
from homeassistant.components.http import StaticPathConfig
from homeassistant.config_entries import SOURCE_IMPORT
from homeassistant.const import Platform
from homeassistant.core import HomeAssistant, callback
from homeassistant.exceptions import ConfigEntryAuthFailed, ConfigEntryNotReady
from homeassistant.helpers.typing import ConfigType

from ._app_kit.repairs import VersionRepairs, async_check_startup_version
from ._app_kit.version import LOADED_VERSION
from ._app_kit.versions import ReleaseVersion
from .client import AuthError, ShopError, async_entry_client
from .const import CONF_SIDECAR, DOMAIN, ICON, PANEL
from .coordinator import ShopCoordinator, ShopEntry
from .http import ShopView
from .repairs import VERSION_REPAIR
from .services import register

PLATFORMS = (Platform.SENSOR,)
FRONTEND_PATH = f"/{DOMAIN}_frontend/{LOADED_VERSION}"
CONFIG_SCHEMA = vol.Schema(
    {vol.Optional(DOMAIN): vol.Schema({vol.Required(CONF_SIDECAR): True})},
    extra=vol.ALLOW_EXTRA,
)


async def async_setup(hass: HomeAssistant, config: ConfigType) -> bool:
    """Register public static assets and an authenticated local API."""
    await hass.http.async_register_static_paths(
        [StaticPathConfig(FRONTEND_PATH, str(Path(__file__).parent / "frontend"), True)]
    )
    hass.http.register_view(ShopView(hass))
    register(hass)
    if DOMAIN in config and not hass.config_entries.async_entries(DOMAIN):
        hass.async_create_task(
            hass.config_entries.flow.async_init(
                DOMAIN, context={"source": SOURCE_IMPORT}, data=config[DOMAIN]
            )
        )
    return True


async def async_setup_entry(hass: HomeAssistant, entry: ShopEntry) -> bool:
    """Load the service through standard HA retry and version repair paths."""
    try:
        client = await async_entry_client(hass, entry)
    except AuthError:
        raise ConfigEntryAuthFailed("Invalid Shop credential") from None
    except ShopError:
        raise ConfigEntryNotReady("Shop credential is not available") from None
    coordinator = ShopCoordinator(hass, entry, client)
    try:
        await coordinator.async_config_entry_first_refresh()
    except ConfigEntryNotReady:
        await async_check_startup_version(hass, entry, VERSION_REPAIR)
        raise
    entry.runtime_data = coordinator
    await hass.config_entries.async_forward_entry_setups(entry, PLATFORMS)
    await panel_custom.async_register_panel(
        hass,
        frontend_url_path=PANEL,
        webcomponent_name="ha-shop-panel",
        sidebar_title="Shop",
        sidebar_icon=ICON,
        module_url=f"{FRONTEND_PATH}/shop.js",
        embed_iframe=False,
        trust_external=True,
    )
    repairs = VersionRepairs(hass, entry, VERSION_REPAIR)
    repairs.async_start()

    @callback
    def report() -> None:
        if coordinator.last_update_success:
            repairs.async_report(ReleaseVersion.parse(coordinator.data.version))

    entry.async_on_unload(coordinator.async_add_listener(report))
    return True


async def async_unload_entry(hass: HomeAssistant, entry: ShopEntry) -> bool:
    if await hass.config_entries.async_unload_platforms(entry, PLATFORMS):
        frontend.async_remove_panel(hass, PANEL)
        return True
    return False
