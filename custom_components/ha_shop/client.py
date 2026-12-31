"""Bounded transport to a single Shop service. Credentials never reach the panel."""

import asyncio
import hashlib
import json
import re
from collections.abc import AsyncGenerator, AsyncIterator
from contextlib import asynccontextmanager
from dataclasses import dataclass
from typing import Literal

from aiohttp import ClientError, ClientResponse, ClientSession
from homeassistant.config_entries import ConfigEntry
from homeassistant.core import HomeAssistant
from homeassistant.helpers.aiohttp_client import async_get_clientsession

from ._app_kit.origin import normalize_backend_url
from ._app_kit.transport import read_bounded
from ._app_kit.versions import ReleaseVersion
from .const import (
    ASSET_TIMEOUT_SECONDS,
    CONF_BACKEND_URL,
    CONF_SIDECAR,
    CONF_TOKEN,
    MAX_ASSET_BYTES,
    MAX_RESPONSE_BYTES,
    MAX_SUMMARY_BYTES,
    REQUEST_TIMEOUT_SECONDS,
    SIDECAR_CREDENTIAL,
    SIDECAR_ORIGIN,
)


class ShopError(Exception):
    """The selected service is unavailable or its reply is incompatible."""


class AuthError(ShopError):
    """The service requires a different bridge credential."""


def _check_download(
    response: ClientResponse, digest: str, sent: dict[str, str]
) -> None:
    """Validate the selected representation before sending any bytes to HA."""
    tag = response.headers.get("ETag")
    if tag != f'"{digest}"' and not (response.status == 200 and tag is None):
        raise ShopError
    if response.status == 304:
        if "If-None-Match" not in sent:
            raise ShopError
        return
    span = response.headers.get("Content-Range", "")
    if response.status == 416:
        match = re.fullmatch(r"bytes \*/([0-9]{1,8})", span)
        if not match or "Range" not in sent or not 0 < int(match[1]) <= MAX_ASSET_BYTES:
            raise ShopError
        return
    length = response.content_length or 0
    if (
        response.content_type != "application/octet-stream"
        or not 0 < length <= MAX_ASSET_BYTES
    ):
        raise ShopError
    if response.status == 206:
        match = re.fullmatch(r"bytes ([0-9]{1,8})-([0-9]{1,8})/([0-9]{1,8})", span)
        if not match or "Range" not in sent:
            raise ShopError
        first, last, size = map(int, match.groups())
        if not first <= last < size <= MAX_ASSET_BYTES or length != last - first + 1:
            raise ShopError
    elif span:
        raise ShopError


@dataclass(frozen=True, slots=True)
class Summary:
    """Only these non-identifying totals go into the HA state machine."""

    version: str
    records: int
    available: int
    mounted: int
    broken: int
    needs_count: int
    low_stock: int
    reorder_requests: int

    @classmethod
    def parse(cls, payload: object) -> Summary:
        if not isinstance(payload, dict):
            raise ShopError
        try:
            ReleaseVersion.parse(payload.get("version"))
            summary = cls(**{name: payload[name] for name in cls.__annotations__})
        except KeyError, ValueError, TypeError:
            raise ShopError from None
        for name in cls.__annotations__:
            if name != "version":
                number = getattr(summary, name)
                if type(number) is not int or number < 0:
                    raise ShopError
        return summary


@dataclass(frozen=True, slots=True)
class Reply:
    status: int
    data: bytes
    etag: str | None

    def json(self) -> object:
        return json.loads(self.data)


class ShopClient:
    """The caller selects a validated route, never a destination or credential."""

    def __init__(self, session: ClientSession, origin: str, token: str) -> None:
        self._session = session
        self._origin = normalize_backend_url(origin)
        if not re.fullmatch(r"[!-~]{32,4096}", token):
            raise AuthError
        self._token = token

    def _headers(self, principal: str | None, *, write: bool) -> dict[str, str]:
        headers = {"Authorization": f"Bearer {self._token}"}
        if write:
            if not principal:
                raise AuthError
            actor = hashlib.sha256(principal.encode()).hexdigest()
            headers["X-Shop-Actor"] = f"ha:{actor}"
        return headers

    @asynccontextmanager
    async def asset(
        self,
        digest: str,
        principal: str,
        *,
        data: AsyncIterator[bytes] | None = None,
        size: int = 0,
        byte_range: str | None = None,
        if_range: str | None = None,
        if_none_match: str | None = None,
    ) -> AsyncGenerator[ClientResponse]:
        """Keep large files streaming in both directions, outside JSON limits."""
        if not re.fullmatch("[a-f0-9]{64}", digest):
            raise ShopError
        headers = self._headers(principal, write=data is not None)
        headers["Accept-Encoding"] = "identity"
        if data is not None:
            if not 0 < size <= MAX_ASSET_BYTES:
                raise ShopError
            headers["Content-Type"] = "application/octet-stream"
            headers["Idempotency-Key"] = digest
            headers["Content-Length"] = str(size)
        else:
            if byte_range is not None:
                headers["Range"] = byte_range
                if if_range is not None:
                    headers["If-Range"] = if_range
            if if_none_match is not None:
                headers["If-None-Match"] = if_none_match
        try:
            async with (
                asyncio.timeout(ASSET_TIMEOUT_SECONDS),
                self._session.request(
                    "PUT" if data is not None else "GET",
                    f"{self._origin}/v1/assets/{digest}",
                    headers=headers,
                    data=data,
                    allow_redirects=False,
                    auto_decompress=False,
                ) as response,
            ):
                if response.status in (401, 403):
                    raise AuthError
                if response.headers.get("Content-Encoding"):
                    raise ShopError
                if data is None and response.status in {200, 206, 304, 416}:
                    _check_download(response, digest, headers)
                elif (
                    response.status not in {200, 400, 404, 409, 413}
                    or response.content_type != "application/json"
                ):
                    raise ShopError
                yield response
        except ClientError, TimeoutError, ValueError:
            raise ShopError from None

    async def request(
        self,
        method: Literal["GET", "POST", "PUT"],
        path: str,
        *,
        principal: str | None = None,
        body: bytes | None = None,
        key: str | None = None,
        revision: str | None = None,
        inferred_revision: bool = False,
        limit: int = MAX_RESPONSE_BYTES,
    ) -> Reply:
        if not path.startswith("/v1/"):
            raise ShopError
        headers = self._headers(principal, write=method != "GET")
        # Bound the decoded reply here; negotiate compression once, at the HA edge.
        headers["Accept-Encoding"] = "identity"
        if method != "GET":
            headers["Content-Type"] = "application/json"
            if key is not None:
                headers["Idempotency-Key"] = key
            if revision is not None:
                headers["If-Match"] = revision
                if inferred_revision:
                    headers["X-Shop-Revision-Source"] = "bridge"
        try:
            async with (
                asyncio.timeout(REQUEST_TIMEOUT_SECONDS),
                self._session.request(
                    method,
                    self._origin + path,
                    headers=headers,
                    data=body,
                    allow_redirects=False,
                ) as response,
            ):
                if response.status in (401, 403):
                    raise AuthError
                if (
                    response.status not in {200, 400, 404, 409, 412, 413, 428}
                    or response.content_type != "application/json"
                ):
                    raise ShopError
                data = await read_bounded(response.content, limit)
                etag = response.headers.get("ETag")
                if (
                    etag
                    and not re.fullmatch(r'"[1-9][0-9]*"', etag)
                    and not (path.endswith("/catalog") and etag == '"0"')
                ):
                    raise ShopError
                return Reply(response.status, data, etag)
        except ClientError, TimeoutError, ValueError:
            raise ShopError from None

    async def async_summary(self) -> Summary:
        reply = await self.request("GET", "/v1/summary", limit=MAX_SUMMARY_BYTES)
        if reply.status != 200:
            raise ShopError
        try:
            return Summary.parse(reply.json())
        except ValueError:
            raise ShopError from None


async def async_entry_client(hass: HomeAssistant, entry: ConfigEntry) -> ShopClient:
    """Resolve an ephemeral same-pod credential only for the YAML sidecar."""
    if entry.data.get(CONF_SIDECAR):
        try:
            token = await hass.async_add_executor_job(SIDECAR_CREDENTIAL.read_text)
        except OSError, UnicodeError:
            raise ShopError from None
        return ShopClient(async_get_clientsession(hass), SIDECAR_ORIGIN, token.strip())
    return ShopClient(
        async_get_clientsession(hass),
        entry.data[CONF_BACKEND_URL],
        entry.data[CONF_TOKEN],
    )
