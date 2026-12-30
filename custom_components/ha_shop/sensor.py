"""One device with aggregate inventory counts, not an entity for each receipt."""

from homeassistant.components.sensor import SensorEntity, SensorEntityDescription
from homeassistant.core import HomeAssistant, callback
from homeassistant.helpers.device_registry import DeviceInfo
from homeassistant.helpers.entity_platform import AddEntitiesCallback
from homeassistant.helpers.update_coordinator import CoordinatorEntity

from .const import DOMAIN
from .coordinator import ShopCoordinator, ShopEntry

_DESCRIPTIONS = tuple(
    SensorEntityDescription(key=key, translation_key=key, icon=f"mdi:{icon}")
    for key, icon in (
        ("records", "package-variant-closed"),
        ("available", "check-circle-outline"),
        ("mounted", "cog-outline"),
        ("broken", "alert-circle-outline"),
        ("needs_count", "clipboard-check-outline"),
        ("low_stock", "package-variant-minus"),
        ("reorder_requests", "cart-outline"),
    )
)


async def async_setup_entry(
    hass: HomeAssistant, entry: ShopEntry, async_add_entities: AddEntitiesCallback
) -> None:
    async_add_entities(ShopSensor(entry, description) for description in _DESCRIPTIONS)


class ShopSensor(CoordinatorEntity[ShopCoordinator], SensorEntity):
    _attr_has_entity_name = True

    def __init__(self, entry: ShopEntry, description: SensorEntityDescription) -> None:
        super().__init__(entry.runtime_data)
        self.entity_description = description
        self._attr_native_value = getattr(self.coordinator.data, description.key)
        self._attr_unique_id = f"{entry.entry_id}_{description.key}"
        self._attr_device_info = DeviceInfo(
            identifiers={(DOMAIN, entry.entry_id)},
            name="Shop",
            model="Inventory",
            manufacturer="KittyCAD",
            sw_version=self.coordinator.data.version,
            configuration_url="homeassistant://ha-shop",
        )

    @callback
    def _handle_coordinator_update(self) -> None:
        self._attr_native_value = getattr(
            self.coordinator.data, self.entity_description.key
        )
        super()._handle_coordinator_update()
