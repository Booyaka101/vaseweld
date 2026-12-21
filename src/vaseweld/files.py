"""Replace generated files only after their complete contents have been written."""

from __future__ import annotations

import os
import tempfile
from collections.abc import Callable
from pathlib import Path


def _atomic_replace(
    path: Path,
    *,
    mode: str,
    encoding: str | None,
    newline: str | None,
    writer: Callable[[object], None],
    write_stream: bool,
) -> None:
    # Follow an existing symlink, as write_text does. The temporary file must be
    # beside the target so replacement never crosses filesystems.
    target = path.resolve()
    temporary: Path | None = None
    try:
        with tempfile.NamedTemporaryFile(
            mode=mode,
            encoding=encoding,
            newline=newline,
            prefix=".vaseweld-",
            dir=target.parent,
            delete=False,
        ) as stream:
            temporary = Path(stream.name)
            if write_stream:
                writer(stream)
        if not write_stream:
            writer(temporary)
        if target.exists():
            temporary.chmod(target.stat().st_mode)
        os.replace(temporary, target)
    finally:
        if temporary is not None:
            temporary.unlink(missing_ok=True)


def atomic_write_via(path: Path, writer: Callable[[Path], None]) -> None:
    """Populate a sibling temp file with ``writer``, then atomically replace ``path``."""
    _atomic_replace(
        path,
        mode="wb",
        encoding=None,
        newline=None,
        writer=writer,  # type: ignore[arg-type]
        write_stream=False,
    )


def atomic_write_text(path: Path, text: str, *, newline: str | None = None) -> None:
    _atomic_replace(
        path,
        mode="w",
        encoding="utf-8",
        newline=newline,
        writer=lambda stream: stream.write(text),  # type: ignore[attr-defined]
        write_stream=True,
    )


def atomic_write_bytes(path: Path, data: bytes) -> None:
    _atomic_replace(
        path,
        mode="wb",
        encoding=None,
        newline=None,
        writer=lambda stream: stream.write(data),  # type: ignore[attr-defined]
        write_stream=True,
    )
