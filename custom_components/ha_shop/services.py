"""Native HA action for reporting one broken piece from a dashboard."""

import hashlib
import json

import probatio as vol
from homeassistant.core import HomeAssistant, ServiceCall, callback
from homeassistant.exceptions import HomeAssistantError, ServiceValidationError
from homeassistant.helpers import config_validation as cv

from .client import ShopError
from .const import DOMAIN, ID_PATTERN, MAX_SUMMARY_BYTES
from .coordinator import loaded

_IDENTIFIER = vol.All(cv.string, vol.Match(f"^{ID_PATTERN}$"))
_SCHEMA = vol.Schema(
    {
        vol.Required("item_id"): _IDENTIFIER,
        vol.Optional("machine_id"): _IDENTIFIER,
        vol.Optional("slot"): _IDENTIFIER,
        vol.Optional("unslotted"): cv.boolean,
        vol.Optional("note"): vol.All(cv.string, vol.Length(min=1, max=500)),
        vol.Optional("revision"): vol.All(vol.Coerce(int), vol.Range(min=1)),
    }
)


@callback
def register(hass: HomeAssistant) -> None:
    async def async_report_broken(call: ServiceCall) -> None:
        coordinator = loaded(hass)
        if coordinator is None:
            raise HomeAssistantError("Shop is unavailable")
        principal = call.context.user_id
        user = await hass.auth.async_get_user(principal) if principal else None
        if not user or not coordinator.permitted(user, write=True):
            raise ServiceValidationError("Inventory control permission required")
        machine = call.data.get("machine_id")
        slot = call.data.get("slot")
        unslotted = call.data.get("unslotted", False)
        if bool(machine) != bool(slot or unslotted) or (slot and unslotted):
            raise ServiceValidationError(
                "For a mounted piece, specify the machine and either slot or unslotted"
            )
        mount = {"machine_id": machine, "slot": slot} if machine else None
        payload = {
            "change": {"action": "break", "mount": mount},
            "note": call.data.get("note"),
        }
        revision = call.data.get("revision")
        path = f"/v1/inventory/{call.data['item_id']}"
        # One HA script can use a single context for several pieces. Retries
        # of the same piece still share a key, even after a revision change.
        identity = (call.context.id, call.data["item_id"], machine, slot)
        operation = hashlib.sha256(json.dumps(identity).encode()).hexdigest()
        try:
            if revision is None:
                current = await coordinator.client.request(
                    "GET", path, limit=MAX_SUMMARY_BYTES * 16
                )
                if current.status != 200 or not current.etag:
                    raise ServiceValidationError("Inventory item not found")
                etag = current.etag
            else:
                etag = f'"{revision}"'
            reply = await coordinator.client.request(
                "POST",
                path + "/events",
                principal=user.id,
                revision=etag,
                inferred_revision=revision is None,
                key=operation,
                body=json.dumps(payload).encode(),
            )
        except ShopError:
            raise HomeAssistantError("Unable to reach Shop") from None
        if reply.status != 200:
            raise ServiceValidationError(
                "No change made. Check the count, revision and tool placement."
            )
        await coordinator.async_request_refresh()

    hass.services.async_register(
        DOMAIN, "report_broken", async_report_broken, schema=_SCHEMA
    )
