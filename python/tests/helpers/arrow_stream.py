"""Arrow C stream helpers for iterator unit tests."""

from __future__ import annotations

import ctypes


class ArrowArrayStream(ctypes.Structure):
    """Mirrors the Arrow C Data Interface ``ArrowArrayStream`` struct layout."""

    _fields_ = [
        ("get_schema", ctypes.c_void_p),
        ("get_next", ctypes.c_void_p),
        ("get_last_error", ctypes.c_void_p),
        ("release", ctypes.c_void_p),
        ("private_data", ctypes.c_void_p),
    ]
