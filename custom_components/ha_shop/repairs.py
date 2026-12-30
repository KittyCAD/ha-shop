"""Use HA App Kit's native backup and matching-release Repair."""

from homeassistant.components.repairs import RepairsFlow
from homeassistant.config_entries import ConfigEntry
from homeassistant.core import HomeAssistant
from homeassistant.util.json import JsonObjectType

from ._app_kit.repairs import VersionRepairSpec, create_version_fix_flow
from ._app_kit.version import LOADED_VERSION
from ._app_kit.versions import ReleaseVersion
from .client import async_entry_client
from .const import CONF_ADDON_SLUG, DOMAIN


async def _async_probe_version(
    hass: HomeAssistant, entry: ConfigEntry
) -> ReleaseVersion:
    client = await async_entry_client(hass, entry)
    snapshot = await client.async_summary()
    return ReleaseVersion.parse(snapshot.version)


def _app_slug(entry: ConfigEntry) -> str | None:
    slug = entry.data.get(CONF_ADDON_SLUG)
    return slug if isinstance(slug, str) else None


VERSION_REPAIR = VersionRepairSpec(
    DOMAIN,
    "Shop",
    "1518511201",
    ReleaseVersion.parse(LOADED_VERSION),
    _async_probe_version,
    _app_slug,
)


async def async_create_fix_flow(
    hass: HomeAssistant, issue_id: str, data: JsonObjectType | None
) -> RepairsFlow:
    """Resolve version mismatch against the owning service entry."""
    return create_version_fix_flow(hass, issue_id, VERSION_REPAIR)
