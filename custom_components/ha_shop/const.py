"""Settings for the single Shop service."""

from pathlib import Path

DOMAIN = "ha_shop"
PANEL = "ha-shop"
ICON = "mdi:package-variant-closed"
CONF_BACKEND_URL = "backend_url"
CONF_TOKEN = "token"
CONF_ADDON_SLUG = "addon_slug"
CONF_SIDECAR = "sidecar"
DEFAULT_BACKEND_URL = "http://127.0.0.1:8080"
SIDECAR_ORIGIN = "http://127.0.0.1:8081"
SIDECAR_CREDENTIAL = Path("/run/ha-shop/bridge")
REQUEST_TIMEOUT_SECONDS = 20
MAX_REQUEST_BYTES = 1024 * 1024
MAX_ASSET_BYTES = 64 * MAX_REQUEST_BYTES
ASSET_TIMEOUT_SECONDS = 150
MAX_RESPONSE_BYTES = 32 * MAX_REQUEST_BYTES
MAX_SUMMARY_BYTES = 16 * 1024
ID_PATTERN = r"[a-zA-Z0-9_-]{1,96}"
