"""Authenticated inventory API for Shop's sidebar, CLI and other HA clients."""

import re
from urllib.parse import urlencode

from aiohttp import web
from homeassistant.core import HomeAssistant
from homeassistant.helpers.http import HomeAssistantView

from ._app_kit.transport import ResponseTooLarge, read_bounded
from .client import ShopClient, ShopError
from .const import DOMAIN, ID_PATTERN, MAX_ASSET_BYTES, MAX_REQUEST_BYTES
from .coordinator import loaded

_ID = ID_PATTERN
_PAGE = {"after", "limit"}
_FILTER = {
    "search",
    "kind",
    "manufacturer",
    "available",
    "needs_count",
    "include_retired",
}
_ROUTES = (
    (re.compile("system|summary|machines"), {"GET"}, set()),
    (re.compile("inventory"), {"GET", "POST"}, _FILTER),
    (re.compile(rf"(?:inventory|products)/{_ID}"), {"GET"}, set()),
    (re.compile(rf"inventory/{_ID}/product"), {"PUT"}, set()),
    (re.compile(rf"products/{_ID}/catalog"), {"GET", "PUT"}, set()),
    (re.compile("catalog/changes"), {"GET"}, _PAGE),
    (re.compile("fusion/documents"), {"GET", "POST"}, set()),
    (re.compile(r"fusion/documents/[a-f0-9]{64}"), {"GET"}, {"version"}),
    (re.compile(r"fusion/components/[a-f0-9]{64}/match"), {"PUT"}, set()),
    (
        re.compile("catalog/fit"),
        {"GET"},
        {"stock_mm", "drill_mm", "depth_mm", "with_product", "machine_id"},
    ),
    (re.compile(r"assets/[a-f0-9]{64}"), {"GET", "PUT"}, set()),
    (re.compile(rf"machines/{_ID}/tools"), {"GET"}, set()),
    (re.compile(rf"inventory/{_ID}/events"), {"GET", "POST"}, _PAGE),
    (re.compile("changes"), {"GET"}, _PAGE),
    (re.compile("imports(?:/(?:preview|check))?"), {"POST"}, set()),
)


def _gzip(request: web.Request, response: web.StreamResponse, size: int) -> None:
    """Require explicit gzip support. aiohttp's default also matches gzip;q=0."""
    response.headers["Vary"] = "Accept-Encoding"
    if size < 512:
        return
    for field in request.headers.getall("Accept-Encoding", []):
        for coding in field.split(","):
            match = re.fullmatch(
                r"gzip(?:\s*;\s*q=(0(?:\.\d{0,3})?|1(?:\.0{0,3})?))?",
                coding.strip(),
                re.IGNORECASE,
            )
            if match and (match[1] is None or float(match[1]) > 0):
                response.enable_compression(force=web.ContentCoding.gzip)
                return


async def _asset(
    client: ShopClient, request: web.Request, digest: str, principal: str
) -> web.StreamResponse:
    write = request.method == "PUT"
    size = request.content_length or 0
    if write:
        if request.content_type != "application/octet-stream":
            raise web.HTTPUnsupportedMediaType
        if (
            request.headers.get("Content-Encoding")
            or request.headers.get("Idempotency-Key") != digest
            or not size
        ):
            raise web.HTTPBadRequest
        if size > MAX_ASSET_BYTES:
            raise web.HTTPRequestEntityTooLarge(
                max_size=MAX_ASSET_BYTES, actual_size=size
            )
    headers = {"Cache-Control": "no-store", "X-Content-Type-Options": "nosniff"}
    result = None
    try:
        async with client.asset(
            digest,
            principal,
            data=request.content.iter_chunked(65536) if write else None,
            size=size,
            byte_range=",".join(request.headers.getall("Range", [])) or None,
            if_range=",".join(request.headers.getall("If-Range", [])) or None,
            if_none_match=",".join(request.headers.getall("If-None-Match", [])) or None,
        ) as upstream:
            if write or upstream.status not in {200, 206, 304, 416}:
                return web.Response(
                    body=await read_bounded(upstream.content, 16384),
                    status=upstream.status,
                    content_type="application/json",
                    headers=headers,
                )
            if "ETag" in upstream.headers:
                headers["ETag"] = upstream.headers["ETag"]
            if upstream.headers.get("Accept-Ranges") == "bytes":
                headers["Accept-Ranges"] = "bytes"
            if upstream.status in {206, 416}:
                headers["Content-Range"] = upstream.headers["Content-Range"]
            if upstream.status in {304, 416}:
                headers["Vary"] = "Accept-Encoding"
                return web.Response(status=upstream.status, headers=headers)
            headers["Content-Disposition"] = f'attachment; filename="{digest}"'
            headers["Content-Security-Policy"] = "default-src 'none'; sandbox"
            result = web.StreamResponse(status=upstream.status, headers=headers)
            result.content_type = "application/octet-stream"
            result.content_length = upstream.content_length
            if upstream.status == 200:
                result.headers["X-Shop-File-Size"] = str(upstream.content_length)
            if upstream.status == 200 and "Range" not in request.headers:
                _gzip(request, result, upstream.content_length or 0)
                if result.compression and "ETag" in headers:
                    result.headers["ETag"] = "W/" + headers["ETag"]
            await result.prepare(request)
            async for chunk in upstream.content.iter_chunked(65536):
                await result.write(chunk)
            await result.write_eof()
            return result
    except ShopError, ResponseTooLarge:
        if result is not None and result.prepared:
            result.force_close()
            raise ConnectionResetError("Incomplete Shop download") from None
        raise web.HTTPBadGateway(reason="Unable to reach Shop") from None


class ShopView(HomeAssistantView):
    """No catch-all forwarding, external destinations or client-supplied actors."""

    url = f"/api/{DOMAIN}/v1/{{path:.*}}"
    name = f"api:{DOMAIN}:v1"
    requires_auth = True

    def __init__(self, hass: HomeAssistant) -> None:
        self._hass = hass

    async def _request(self, request: web.Request, path: str) -> web.StreamResponse:
        route = next((r for r in _ROUTES if r[0].fullmatch(path)), None)
        if route is None:
            raise web.HTTPNotFound
        _, methods, query = route
        method = request.method
        if method not in ("GET", "POST", "PUT") or method not in methods:
            raise web.HTTPMethodNotAllowed(request.method, methods)
        write = request.method != "GET"
        if (
            len(request.query_string) > 4096
            or (write and request.query)
            or request.query.keys() - query
            or len(request.query) != len(set(request.query))
        ):
            raise web.HTTPBadRequest(reason="Unsupported Shop query")
        coordinator = loaded(self._hass)
        if coordinator is None:
            raise web.HTTPServiceUnavailable
        user = request["hass_user"]
        if not coordinator.permitted(user, write=write):
            raise web.HTTPForbidden
        if not write and request.can_read_body:
            raise web.HTTPBadRequest
        if path.startswith("assets/"):
            return await _asset(coordinator.client, request, path[7:], user.id)
        if write and request.content_type != "application/json":
            raise web.HTTPUnsupportedMediaType
        if (request.content_length or 0) > MAX_REQUEST_BYTES:
            raise web.HTTPRequestEntityTooLarge(
                max_size=MAX_REQUEST_BYTES, actual_size=request.content_length or 0
            )
        try:
            data = (
                await read_bounded(request.content, MAX_REQUEST_BYTES)
                if write
                else None
            )
        except ResponseTooLarge:
            raise web.HTTPRequestEntityTooLarge(
                max_size=MAX_REQUEST_BYTES, actual_size=MAX_REQUEST_BYTES + 1
            ) from None
        suffix = "?" + urlencode(list(request.query.items())) if request.query else ""
        headers = {"Cache-Control": "no-store", "X-Content-Type-Options": "nosniff"}
        try:
            result = await coordinator.client.request(
                method,
                f"/v1/{path}{suffix}",
                body=data,
                principal=user.id,
                key=request.headers.get("Idempotency-Key"),
                revision=request.headers.get("If-Match"),
            )
        except ShopError:
            raise web.HTTPBadGateway(reason="Unable to reach Shop") from None
        if result.etag:
            headers["ETag"] = result.etag
        if path == "system" and result.status == 200:
            return web.json_response(
                {
                    "version": coordinator.data.version,
                    "access": "operator"
                    if coordinator.permitted(user, write=True)
                    else "reader",
                },
                headers=headers,
            )
        if (
            write
            and result.status == 200
            and path not in {"imports/preview", "imports/check"}
            and not path.endswith("/catalog")
            and not path.startswith("fusion/")
        ):
            self._hass.async_create_task(coordinator.async_request_refresh())
        response = web.Response(
            body=result.data,
            content_type="application/json",
            status=result.status,
            headers=headers,
            zlib_executor_size=8192,
        )
        if not write and result.status == 200:
            _gzip(request, response, len(result.data))
        return response

    get = post = put = _request
