"""IPADDRESS Arrow columns through the Cython and native PyO3 iterators."""

from __future__ import annotations

import copy
import ctypes
import pickle
import random
import re
import subprocess
import sys

from ipaddress import IPv4Address, IPv6Address, ip_address
from pathlib import Path

import pytest

from snowflake.connector._internal.arrow_context import ArrowConverterContext
from snowflake.connector._internal.arrow_stream_utils import create_row_iterator, create_table_iterator
from snowflake.connector._internal.errorcode import ER_FAILED_TO_CONVERT_ROW_TO_PYTHON_TYPE
from snowflake.connector.errors import InterfaceError
from tests.compatibility import native_arrow_enabled
from tests.helpers.arrow_stream import ArrowArrayStream


pa = pytest.importorskip("pyarrow")

_VALUES = [
    "192.168.0.1",
    None,
    "2001:db8::1",
    "0.0.0.0",
    "255.255.255.255",
    "::",
    "::1",
    "::ffff:10.0.0.1",
    "2001:0db8:0000:0000:0000:0000:0000:0001",
    "ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
    "fe80::1%eth0",
    "1.2.3.4",
    "10.0.0.255",
    "1::",
    "::ffff",
    "2001:DB8::A",
    "1:2:3:4:5:6:7::",
    "::2:3:4:5:6:7:8",
    "1:2:3::6:7:8",
    "1:2:3:4:5:6:7:8",
    "0:0:0:0:0:0:0:1",
    "::ffff:1.2.3.4",
    "1:02:003:0004::",
    "0::",
    "::0",
    "aBcD::eF01",
    "1::1.2.3.4",
    "1:2:3:4:5:6:1.2.3.4",
    "fe80::1%1",
]
_EXPECTED = [None if value is None else ip_address(value) for value in _VALUES]

_INVALID_VALUES = [
    "not-an-ip",
    "10.0.0.0/8",
    "2001:db8::/32",
    "",
    "1.2.3",
    "1.2.3.4.5",
    "01.2.3.4",
    "00.0.0.0",
    "256.0.0.1",
    "1.2.3.4.",
    "1234.0.0.1",
    "+1.2.3.4",
    " 1.2.3.4",
    "1.2.3.4 ",
    "1.2.3.4\0",
    "\u0661.2.3.4",
    "\uff11.2.3.4",
    "1:2:3:4:5:6:7:8::",
    "::1:2:3:4:5:6:7:8",
    "1:2:3:4::5:6:7:8",
    "1:2:3:4:5:6:7:8:9",
    "1:2:3:4:5:6:7",
    "1:2:3:4:5:6:7:8:",
    ":1:2:3:4:5:6:7:8",
    ":1::",
    ":::",
    "1:::2",
    "1::2::3",
    "12345::1",
    "00001::",
    "1:",
    "g::1",
    "\u00e9::1",
    "\u0661::1",
    "2001:db8::1\0",
    "fe80::1%",
    "1:2:3:4:5:6:7:1.2.3.4",
    "::1:2:3:4:5:6:1.2.3.4",
]

_PYTHON_ROOT = Path(__file__).resolve().parents[2]


def _assert_same_address(converted: object, expected: IPv4Address | IPv6Address, text: str) -> None:
    assert type(converted) is type(expected), text
    assert converted == expected, text
    assert (str(converted), repr(converted), hash(converted)) == (str(expected), repr(expected), hash(expected)), text
    assert converted.packed == expected.packed, text
    if isinstance(expected, IPv6Address):
        assert (converted.scope_id, converted.ipv4_mapped) == (expected.scope_id, expected.ipv4_mapped), text
    for clone in (pickle.loads(pickle.dumps(converted)), copy.deepcopy(converted)):
        assert (type(clone), clone, str(clone)) == (type(expected), expected, str(expected)), text


def _random_ipv6_text(rng: random.Random) -> str:
    """Random IPv6 text with varied padding and case, optional embedded IPv4, and `::` over any zero run."""
    groups = [rng.choice([0, 0, rng.getrandbits(16)]) for _ in range(8)]
    hex_count = 6 if rng.random() < 0.2 else 8
    texts = []
    for group in groups[:hex_count]:
        digits = f"{group:0{rng.randint(len(f'{group:x}'), 4)}x}"
        texts.append("".join(rng.choice([c, c.upper()]) for c in digits))
    tail = [str(IPv4Address(rng.getrandbits(32)))] if hex_count == 6 else []
    zero_runs = [
        (start, end)
        for start in range(hex_count)
        for end in range(start + 1, hex_count + 1)
        if not any(groups[start:end])
    ]
    if zero_runs and rng.random() < 0.8:
        start, end = rng.choice(zero_runs)
        return ":".join(texts[:start]) + "::" + ":".join(texts[end:] + tail)
    return ":".join(texts + tail)


def _fuzz_inputs(count: int) -> list[str]:
    """Valid addresses in varied forms plus grammar tokens and mutations around the parsers' edge cases."""
    rng = random.Random(4437971)
    alphabet = "0123456789abcdefABCDEF:.%/ +-\0g\u00e9\u0661\uff11"
    tokens = ["", "0", "1", "00", "0000", "00000", "ffff", "FFFF", "255", "256", "1.2.3.4", ":", "::", ".", "%eth0"]
    inputs = []
    for _ in range(count):
        kind = rng.randrange(4)
        if kind == 0:
            text = _random_ipv6_text(rng)
        elif kind == 1:
            octets = [str(rng.getrandbits(8)) for _ in range(4)]
            if rng.random() < 0.2:
                octets[rng.randrange(4)] = "0" + octets[rng.randrange(4)]
            text = ".".join(octets)
        elif kind == 2:
            text = _random_ipv6_text(rng) if rng.random() < 0.5 else str(IPv4Address(rng.getrandbits(32)))
            for _ in range(rng.randint(1, 3)):
                position = rng.randint(0, len(text))
                edit = rng.randrange(3)
                if edit == 0:
                    text = text[:position] + rng.choice(alphabet) + text[position:]
                elif edit == 1:
                    text = text[:position] + text[position + 1 :]
                else:
                    text = text[:position] + rng.choice(alphabet) + text[position + 1 :]
        else:
            text = "".join(rng.choice(tokens) for _ in range(rng.randint(1, 10)))
        inputs.append(text)
    return inputs


def _ip_address_error(text: str) -> str:
    with pytest.raises(ValueError) as error:
        ip_address(text)
    return str(error.value)


def _random_addresses(count: int) -> list[str]:
    rng = random.Random(4345125)
    addresses: list[str] = []
    for _ in range(count):
        addresses.append(str(IPv4Address(rng.getrandbits(32))))
        groups = [rng.choice([0, 0, rng.getrandbits(16)]) for _ in range(8)]
        address = IPv6Address(int("".join(f"{group:04x}" for group in groups), 16))
        addresses += [str(address), address.exploded, address.compressed.upper()]
    return addresses


_ITERATORS = [
    pytest.param(False, id="cython"),
    pytest.param(
        True,
        id="native",
        marks=pytest.mark.skipif(not native_arrow_enabled(), reason="native-arrow is not built"),
    ),
]


def _export_stream(stream: ArrowArrayStream, values: list[str | None]) -> int:
    schema = pa.schema([pa.field("ip", pa.string(), metadata={"logicalType": "IPADDRESS"})])
    batch = pa.record_batch([pa.array(values, type=pa.string())], schema=schema)
    reader = pa.RecordBatchReader.from_batches(schema, [batch])
    stream_ptr = ctypes.addressof(stream)
    reader._export_to_c(stream_ptr)
    return stream_ptr


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
@pytest.mark.parametrize("use_numpy", [False, True], ids=["python", "numpy"])
def test_row_iterator_matches_python_ip_address(use_core_arrow: bool, use_numpy: bool) -> None:
    stream = ArrowArrayStream()
    rows = list(
        create_row_iterator(
            _export_stream(stream, _VALUES),
            context=ArrowConverterContext(timezone="UTC"),
            use_numpy=use_numpy,
            use_core_arrow=use_core_arrow,
        )
    )

    for text, (converted,), expected in zip(_VALUES, rows, _EXPECTED, strict=True):
        if expected is None:
            assert converted is None
        else:
            _assert_same_address(converted, expected, text)


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
def test_row_iterator_matches_python_ip_address_for_random_addresses(use_core_arrow: bool) -> None:
    values = _random_addresses(2_000)
    stream = ArrowArrayStream()
    rows = create_row_iterator(
        _export_stream(stream, values),
        context=ArrowConverterContext(timezone="UTC"),
        use_core_arrow=use_core_arrow,
    )

    for value, (converted,) in zip(values, rows, strict=True):
        _assert_same_address(converted, ip_address(value), value)


def _assert_rejected_like_ip_address(text: str, use_core_arrow: bool) -> None:
    stream = ArrowArrayStream()
    rows = create_row_iterator(
        _export_stream(stream, [text]),
        context=ArrowConverterContext(timezone="UTC"),
        use_core_arrow=use_core_arrow,
    )

    with pytest.raises(InterfaceError, match=re.escape(_ip_address_error(text))) as error:
        list(rows)
    assert error.value.errno == ER_FAILED_TO_CONVERT_ROW_TO_PYTHON_TYPE, repr(text)


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
@pytest.mark.parametrize("text", _INVALID_VALUES)
def test_row_iterator_rejects_invalid_ip_address_text(use_core_arrow: bool, text: str) -> None:
    _assert_rejected_like_ip_address(text, use_core_arrow)


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
def test_row_iterator_matches_python_ip_address_for_fuzzed_text(use_core_arrow: bool) -> None:
    valid, invalid = [], []
    for text in _fuzz_inputs(10_000):
        try:
            valid.append((text, ip_address(text)))
        except ValueError:
            invalid.append(text)
    assert len(valid) > 3_000 and len(invalid) > 3_000

    stream = ArrowArrayStream()
    rows = create_row_iterator(
        _export_stream(stream, [text for text, _ in valid]),
        context=ArrowConverterContext(timezone="UTC"),
        use_core_arrow=use_core_arrow,
    )
    for (text, expected), (converted,) in zip(valid, rows, strict=True):
        _assert_same_address(converted, expected, text)
    for text in invalid:
        _assert_rejected_like_ip_address(text, use_core_arrow)


_ISOLATED_PRELUDE = """
import ctypes
import os
import sys

import pyarrow as pa

sys.path.insert(0, os.getcwd())
from snowflake.connector._internal.arrow_context import ArrowConverterContext
from snowflake.connector._internal.arrow_stream_utils import create_row_iterator
from tests.helpers.arrow_stream import ArrowArrayStream

USE_CORE_ARROW = sys.argv[1] == "True"


def convert(values):
    schema = pa.schema([pa.field("ip", pa.string(), metadata={"logicalType": "IPADDRESS"})])
    batch = pa.record_batch([pa.array(values, type=pa.string())], schema=schema)
    stream = ArrowArrayStream()
    pa.RecordBatchReader.from_batches(schema, [batch])._export_to_c(ctypes.addressof(stream))
    iterator = create_row_iterator(
        ctypes.addressof(stream), context=ArrowConverterContext(timezone="UTC"), use_core_arrow=USE_CORE_ARROW
    )
    return [row[0] for row in iterator]
"""


def _run_isolated(code: str, use_core_arrow: bool) -> str:
    """Runs `code` in a fresh interpreter, since the converters cache the ipaddress types per process."""
    result = subprocess.run(
        [sys.executable, "-c", _ISOLATED_PRELUDE + code, str(use_core_arrow)],
        cwd=_PYTHON_ROOT,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert result.returncode == 0, result.stderr
    return result.stdout.strip()


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
def test_row_iterator_initializes_concurrently(use_core_arrow: bool) -> None:
    code = """
import threading

sys.setswitchinterval(1e-6)
barrier = threading.Barrier(16)
results = []


def worker():
    barrier.wait()
    results.append(convert(["10.0.0.1", "2001:db8::1"] * 50))


threads = [threading.Thread(target=worker) for _ in range(16)]
for thread in threads:
    thread.start()
for thread in threads:
    thread.join()
print(len(results), {tuple(map(str, result)) for result in results} == {("10.0.0.1", "2001:db8::1") * 50})
"""
    assert _run_isolated(code, use_core_arrow) == "16 True"


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
def test_row_iterator_raises_when_ipaddress_cannot_be_imported(use_core_arrow: bool) -> None:
    code = """
import importlib.abc

from snowflake.connector.errors import InterfaceError


class BlockIpAddress(importlib.abc.MetaPathFinder):
    def find_spec(self, fullname, path, target=None):
        if fullname == "ipaddress":
            raise ImportError("ipaddress is blocked")
        return None


sys.modules.pop("ipaddress", None)
sys.meta_path.insert(0, BlockIpAddress())
try:
    convert(["10.0.0.1"])
except InterfaceError as error:
    print(error.errno, "ipaddress is blocked" in str(error))
"""
    assert _run_isolated(code, use_core_arrow) == f"{ER_FAILED_TO_CONVERT_ROW_TO_PYTHON_TYPE} True"


@pytest.mark.parametrize("use_core_arrow", _ITERATORS)
def test_table_iterator_keeps_ip_address_as_text(use_core_arrow: bool) -> None:
    stream = ArrowArrayStream()
    batches = list(
        create_table_iterator(
            _export_stream(stream, _VALUES),
            context=ArrowConverterContext(timezone="UTC"),
            use_core_arrow=use_core_arrow,
        )
    )

    table = pa.Table.from_batches(batches)
    assert table.schema.field("ip").type == pa.string()
    assert table.column("ip").to_pylist() == _VALUES
