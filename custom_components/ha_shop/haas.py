"""Consume a single loaded Haas Stats snapshot. Never copy its configuration."""

from datetime import UTC, datetime

from homeassistant.config_entries import ConfigEntryState
from homeassistant.core import HomeAssistant, callback


def _last_seen(value: object) -> str | None:
    if not isinstance(value, datetime) or value.tzinfo is None:
        return None
    return value.astimezone(UTC).isoformat(timespec="milliseconds")


def _table(source: object) -> dict[str, object] | None:
    if not isinstance(source, dict) or not isinstance(source.get("tools"), list):
        return None
    return {
        "table_kind": source.get("table_kind", "unknown"),
        "station_count": source.get("station_count"),
        "raw_slot_count": source.get("raw_slot_count", 0),
        "unassigned_tool_count": source.get("unassigned_tool_count", 0),
        "tools": [
            {key: row.get(key) for key in ("tool_id", "pocket", "state", "tool_type")}
            for row in source["tools"]
            if isinstance(row, dict)
        ],
    }


@callback
def collector_snapshot(hass: HomeAssistant) -> dict[str, object] | None:
    """Allowlist the public model fields needed for inventory pairings."""
    entries = [
        entry
        for entry in hass.config_entries.async_entries("haas_stats")
        if entry.state is ConfigEntryState.LOADED
    ]
    if len(entries) != 1:
        return None
    coordinator = getattr(entries[0], "runtime_data", None)
    if not getattr(coordinator, "last_update_success", False):
        return None
    machines = getattr(getattr(coordinator, "data", None), "machines", None)
    if not isinstance(machines, dict):
        return None
    try:
        return {
            "machines": [
                {
                    "id": machine.id,
                    "name": machine.name,
                    "model": machine.model,
                    "available": machine.available,
                    "last_seen": _last_seen(getattr(machine, "last_seen", None)),
                    "tools": _table(machine.tools),
                }
                for machine in machines.values()
            ]
        }
    except AttributeError:
        return None
