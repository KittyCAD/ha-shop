"""Project Fusion tools onto catalog evidence, not a machining program."""

from __future__ import annotations

import hashlib
import json
import math
from dataclasses import dataclass


def text(value: object, limit: int = 256) -> str | None:
    if not isinstance(value, str):
        return None
    value = " ".join(value.split()).encode("utf-8")[:limit].decode("utf-8", "ignore")
    return value.strip() or None


def positive(value: object) -> float | None:
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        if math.isfinite(value) and value > 0:
            return float(value)
    return None


def identifier(value: object) -> str | None:
    """Do not turn a truncated or whitespace-collapsed SKU into another SKU."""
    if not isinstance(value, str) or not value.strip():
        return None
    value = value.strip()
    if len(value.encode()) > 256 or not value.isprintable():
        return None
    return value


def integer(value: object) -> int | None:
    number = positive(value)
    return int(number) if number and number.is_integer() and number < 2**31 else None


def fingerprint(value: object) -> str:
    encoded = json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False)
    return hashlib.sha256(encoded.encode("utf-8")).hexdigest()


def millimeters(value: object, unit: object) -> float | None:
    number = positive(value)
    if number is None:
        return None
    if unit == "inches":
        return round(number * 25.4, 8) or None
    return number if unit == "millimeters" else None


@dataclass(frozen=True)
class Component:
    role: str
    name: str | None
    kind: str | None
    vendor: str | None
    part_number: str | None
    guid: str | None
    shape: str | None
    diameter_mm: float | None
    shank_mm: float | None
    length_mm: float | None
    flutes: int | None

    @classmethod
    def read(cls, raw: dict, *, holder: bool = False) -> Component:
        geometry = raw.get("geometry") or {}
        unit = raw.get("unit")
        # Deliberately exclude T/H/D, feeds, presets and the other half of the
        # assembly. A replacement holder must not invalidate a known cutter.
        # Projection below the holder and assembly gauge length vary by
        # setup. Preserve the latter on the operation, never on the cutter.
        geometry_only = {
            key: value
            for key, value in geometry.items()
            if key not in {"assemblyGaugeLength", "LB"}
        }
        shape = (
            [unit, raw.get("segments"), raw.get("gaugeLength")]
            if holder
            else [unit, geometry_only]
        )
        return cls(
            role="holder" if holder else "cutter",
            name=text(raw.get("description")),
            kind=text(raw.get("type")),
            vendor=identifier(raw.get("vendor")),
            part_number=identifier(raw.get("product-id")),
            guid=identifier(raw.get("guid")),
            shape=fingerprint(shape) if any(shape[1:]) else None,
            diameter_mm=millimeters(geometry.get("DC"), unit),
            shank_mm=millimeters(geometry.get("SFDM"), unit),
            length_mm=millimeters(
                raw.get("gaugeLength") if holder else geometry.get("OAL"), unit
            ),
            flutes=integer(geometry.get("NOF")),
        )


@dataclass(frozen=True)
class Assembly:
    cutter: Component
    holder: Component | None
    number: int | None
    length_offset: int | None
    diameter_offset: int | None
    assembly_gauge_mm: float | None

    @classmethod
    def read(cls, content: str) -> Assembly:
        raw = json.loads(content)
        if not isinstance(raw, dict):
            raise ValueError("Expected a Fusion tool")
        if "data" in raw:
            (raw,) = raw["data"]
        if not isinstance(raw, dict) or not raw or raw.get("type") == "holder":
            raise ValueError("Expected a single tool, not a holder")
        post = raw.get("post-process") or {}
        holder = raw.get("holder")
        if not raw.get("type") or not isinstance(post, dict):
            raise ValueError("Malformed Fusion tool")
        if holder and (not isinstance(holder, dict) or holder.get("type") != "holder"):
            raise ValueError("Malformed Fusion holder")
        return cls(
            Component.read(raw),
            Component.read(holder, holder=True) if holder else None,
            integer(post.get("number")),
            integer(post.get("length-offset")),
            integer(post.get("diameter-offset")),
            millimeters(
                (raw.get("geometry") or {}).get("assemblyGaugeLength"), raw.get("unit")
            ),
        )
