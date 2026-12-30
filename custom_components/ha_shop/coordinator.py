"""Aggregate-only dashboard updates and HA access checks."""

import json
import logging
from datetime import timedelta

from homeassistant.auth.models import User
from homeassistant.auth.permissions.const import POLICY_CONTROL, POLICY_READ
from homeassistant.config_entries import ConfigEntry, ConfigEntryState
from homeassistant.const import Platform
from homeassistant.core import HomeAssistant, callback
from homeassistant.exceptions import ConfigEntryAuthFailed
from homeassistant.helpers import entity_registry as er
from homeassistant.helpers.update_coordinator import DataUpdateCoordinator, UpdateFailed

from .client import AuthError, ShopClient, ShopError, Summary
from .const import CONF_SIDECAR, DOMAIN
from .haas import collector_snapshot

_LOGGER = logging.getLogger(__name__)
type ShopEntry = ConfigEntry[ShopCoordinator]


class ShopCoordinator(DataUpdateCoordinator[Summary]):
    def __init__(
        self, hass: HomeAssistant, entry: ShopEntry, client: ShopClient
    ) -> None:
        super().__init__(
            hass,
            _LOGGER,
            config_entry=entry,
            name=DOMAIN,
            update_interval=timedelta(seconds=30),
            always_update=False,
        )
        self.client = client
        self.entry = entry
        self._has_collector = False

    async def _async_update_data(self) -> Summary:
        try:
            summary = await self.client.async_summary()
        except AuthError:
            if self.entry.data.get(CONF_SIDECAR):
                raise UpdateFailed("Shop sidecar cannot authenticate") from None
            raise ConfigEntryAuthFailed("Shop bridge credential rejected") from None
        except ShopError:
            raise UpdateFailed("Shop is unavailable") from None
        # A same-pod server consumes its own loopback collector. Other
        # installations can reuse the loaded HA integration without sharing
        # credentials or making a second call to the controller.
        if not self.entry.data.get(CONF_SIDECAR):
            snapshot = collector_snapshot(self.hass)
            if snapshot is not None or self._has_collector:
                try:
                    response = await self.client.request(
                        "POST",
                        "/v1/internal/haas",
                        principal="haas_stats",
                        body=json.dumps(
                            snapshot or {"unavailable": True, "machines": []}
                        ).encode(),
                    )
                    self._has_collector = (
                        snapshot is not None and response.status == 200
                    )
                except ShopError:
                    _LOGGER.debug("Optional Haas Stats feed unavailable")
        return summary

    @callback
    def permitted(self, user: User, *, write: bool) -> bool:
        """Follow HA's read/control policy on the inventory entity, even if renamed."""
        if not user.is_active:
            return False
        if user.is_admin:
            return True
        entity_id = er.async_get(self.hass).async_get_entity_id(
            Platform.SENSOR, DOMAIN, f"{self.entry.entry_id}_records"
        )
        if entity_id is None or self.hass.states.get(entity_id) is None:
            return False
        return user.permissions.check_entity(entity_id, POLICY_READ) and (
            not write or user.permissions.check_entity(entity_id, POLICY_CONTROL)
        )


@callback
def loaded(hass: HomeAssistant) -> ShopCoordinator | None:
    for entry in hass.config_entries.async_entries(DOMAIN):
        if entry.state is ConfigEntryState.LOADED:
            return entry.runtime_data
    return None
