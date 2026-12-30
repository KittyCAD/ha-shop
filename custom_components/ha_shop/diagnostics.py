"""Do not export origins, credentials, inventory, notes or receipt identifiers."""

from homeassistant.core import HomeAssistant

from ._app_kit.version import LOADED_VERSION
from .coordinator import ShopEntry


async def async_get_config_entry_diagnostics(
    hass: HomeAssistant, entry: ShopEntry
) -> dict[str, str | bool]:
    return {
        "companion_version": LOADED_VERSION,
        "service_version": entry.runtime_data.data.version,
        "available": entry.runtime_data.last_update_success,
    }
