"""Private, atomic scan output. Only the HA CLI handles authentication."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
from collections.abc import Generator
from contextlib import suppress
from pathlib import Path
from typing import TYPE_CHECKING
from urllib.parse import urlsplit

from .components import fingerprint
from .reader import Scan
from .sync import SyncError, cli_executable

if TYPE_CHECKING:
    import adsk.core


def cache_path(user: str, hub: str) -> Path:
    root = (
        Path(os.environ.get("LOCALAPPDATA", Path.home() / "AppData/Local"))
        if sys.platform == "win32"
        else Path.home() / "Library/Caches"
    )
    return root / "ha-shop" / (fingerprint([user, hub, "cam-v1"]) + ".json")


def read_cache(path: Path) -> dict:
    try:
        if not path.is_symlink() and path.stat().st_size <= 64 * 1024 * 1024:
            data = json.loads(path.read_bytes())
            if isinstance(data, dict):
                return data
    except (OSError, ValueError, RecursionError):
        pass
    return {}


def save_cache(path: Path, cache: dict) -> None:
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(
        "w", encoding="utf-8", dir=path.parent, delete=False
    ) as stream:
        temp = Path(stream.name)
        try:
            json.dump(
                cache,
                stream,
                ensure_ascii=False,
                allow_nan=False,
                separators=(",", ":"),
            )
            stream.close()
            temp.replace(path)
        finally:
            stream.close()
            temp.unlink(missing_ok=True)


def export(
    app: adsk.core.Application, scan: Scan, output: Path, cache_file: Path
) -> Generator[None, None, None]:
    """Commit only a completed scan. Closing the iterator cancels safely."""
    cache = read_cache(cache_file)
    with tempfile.NamedTemporaryFile("wb", dir=output.parent, delete=False) as stream:
        temp = Path(stream.name)
        try:
            for row in scan.collect(app, cache):
                if row:
                    stream.write(row)
                yield
            stream.close()
            if scan.documents:
                temp.replace(output)
            with suppress(OSError):
                save_cache(cache_file, cache)
        finally:
            stream.close()
            temp.unlink(missing_ok=True)


def destination() -> str | None:
    """No CLI configuration is necessary for file export."""
    if not (
        os.environ.get("HOME_ASSISTANT_TOKEN")
        or os.environ.get("HOME_ASSISTANT_TOKEN_FILE")
    ):
        return None
    try:
        target = urlsplit(os.environ.get("HOME_ASSISTANT_URL", ""))
        if (
            target.scheme == "https"
            and target.hostname
            and target.path in ("", "/")
            and not (
                target.username or target.password or target.query or target.fragment
            )
        ):
            cli_executable()
            return target.netloc
    except (SyncError, ValueError):
        pass
    return None


def upload(path: Path, host: str) -> bool:
    """Run off the Fusion thread. No job content or credentials on argv."""
    if host != destination():
        return False
    try:
        result = subprocess.run(
            [
                cli_executable(),
                "--transport",
                "home-assistant",
                "fusion",
                "import",
                "--input",
                str(path),
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            timeout=900,
            check=False,
        )
        return result.returncode == 0
    except (OSError, subprocess.TimeoutExpired, SyncError):
        return False
