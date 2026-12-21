"""
Tests for ci/test_matrix/generate_matrix.py.

Run with:
    python -m pytest ci/test_matrix/test_generate_matrix.py -q
or:
    python -m unittest ci/test_matrix/test_generate_matrix.py
"""

from __future__ import annotations

import io
import itertools
import json
import os
import subprocess
import sys
import tempfile
import tomllib
import unittest
from contextlib import redirect_stderr
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import generate_matrix as gm  # noqa: E402
import python_coverage_plan  # noqa: E402
import rust_coverage_plan


# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

def _write_model(text: str) -> Path:
    """Write a Python coverage model module to a fresh tempfile and return its path."""
    f = tempfile.NamedTemporaryFile("w", suffix=".py", delete=False)
    f.write(text)
    f.close()
    return Path(f.name)


# ---------------------------------------------------------------------------
# Pairwise + parser
# ---------------------------------------------------------------------------

class PairwiseTests(unittest.TestCase):
    def test_pairwise_covers_all_pairs(self) -> None:
        """Every (param_i, val_i, param_j, val_j) pair must appear at least once."""
        param_values = [["a", "b", "c"], ["1", "2"], ["x", "y", "z"]]
        cover = gm.pairwise(param_values)
        n = len(param_values)
        for i, j in itertools.combinations(range(n), 2):
            for vi in param_values[i]:
                for vj in param_values[j]:
                    self.assertTrue(
                        any(c[i] == vi and c[j] == vj for c in cover),
                        f"pair ({i}={vi}, {j}={vj}) not covered",
                    )

    def test_pairwise_minimal(self) -> None:
        """For 3x3x3, pairwise should produce <= full cartesian (27)."""
        cover = gm.pairwise([["a", "b", "c"]] * 3)
        self.assertLess(len(cover), 27)


class LoadModelTests(unittest.TestCase):
    """Exercises load_model() — the Python-module coverage-model loader."""

    def test_load_basic(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu', 'macos'], 'Arch': ['x64', 'arm']}\n"
            "CONSTRAINTS = [lambda x: False if x['OS'] == 'macos' and x['Arch'] == 'x64' else True]\n"
            "PR_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64'}]\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            params, constraints, _merge_valid, pr_cells, _mq_cells, json_cells = gm.load_model(path)
            self.assertEqual(params, {"OS": ["ubuntu", "macos"], "Arch": ["x64", "arm"]})
            self.assertEqual(len(constraints), 1)
            self.assertTrue(callable(constraints[0]))
            # Predicate semantics: macos+arm valid, macos+x64 invalid.
            self.assertTrue(constraints[0]({"OS": "macos", "Arch": "arm"}))
            self.assertFalse(constraints[0]({"OS": "macos", "Arch": "x64"}))
            self.assertEqual(pr_cells, [{"OS": "ubuntu", "Arch": "x64"}])
            self.assertEqual(json_cells, {"pr": [], "merge_queue": [], "merge": [], "nightly": []})
        finally:
            path.unlink(missing_ok=True)

    def test_load_json_sections(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu', 'macos'], 'Arch': ['x64', 'arm']}\n"
            "CONSTRAINTS = [lambda x: False if x['OS'] == 'macos' and x['Arch'] == 'x64' else True]\n"
            "PR_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64'}]\n"
            "JSON_CELLS = {\n"
            "    'pr':      [{'OS': 'ubuntu', 'Arch': 'x64'}],\n"
            "    'merge':   [{'OS': 'macos',  'Arch': 'arm'}],\n"
            "    'nightly': [],\n"
            "}\n"
        )
        try:
            _params, _c, _mv, _pr, _mq, json_cells = gm.load_model(path)
            self.assertEqual(json_cells["pr"], [{"OS": "ubuntu", "Arch": "x64"}])
            self.assertEqual(json_cells["merge"], [{"OS": "macos", "Arch": "arm"}])
            self.assertEqual(json_cells["nightly"], [])
        finally:
            path.unlink(missing_ok=True)

    def test_constraints_must_be_callable(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu']}\n"
            "PR_CELLS = []\n"
            "CONSTRAINTS = [{'if': {'OS': 'ubuntu'}, 'then': {'OS': 'ubuntu'}}]\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("callable", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_constraints_must_be_a_list(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu']}\n"
            "PR_CELLS = []\n"
            "CONSTRAINTS = 'not a list'\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("CONSTRAINTS", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_pr_cell_missing_param_raises(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu'], 'Arch': ['x64'], 'Cloud': ['aws']}\n"
            "PR_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64'}]\n"  # missing Cloud
            "CONSTRAINTS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("PR_CELLS", str(ctx.exception))
            self.assertIn("Cloud", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_pr_cell_extra_key_raises(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu'], 'Arch': ['x64']}\n"
            "PR_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64', 'Bogus': 'x'}]\n"
            "CONSTRAINTS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("Bogus", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_json_cell_missing_param_raises(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu'], 'Arch': ['x64'], 'Cloud': ['aws']}\n"
            "PR_CELLS = []\n"
            "CONSTRAINTS = []\n"
            "JSON_CELLS = {'pr': [{'OS': 'ubuntu', 'Arch': 'x64'}], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("JSON_CELLS", str(ctx.exception))
            self.assertIn("Cloud", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_unknown_json_trigger_level_raises(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu']}\n"
            "PR_CELLS = []\n"
            "CONSTRAINTS = []\n"
            "JSON_CELLS = {'foo': [{'OS': 'ubuntu'}]}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("'foo'", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_missing_params_raises(self) -> None:
        path = _write_model(
            "PR_CELLS = []\n"
            "CONSTRAINTS = []\n"
            "JSON_CELLS = {}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("PARAMS", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_block_list_function_constraint(self) -> None:
        """
        Lock in support for the recommended block-list shape: a single
        is_valid(c) function that returns False for explicitly-forbidden
        combos and falls through to True for everything else.
        """
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu', 'macos'], 'Arch': ['x64', 'arm']}\n"
            "def is_valid(c):\n"
            "    if c['OS'] == 'macos':\n"
            "        if c['Arch'] == 'x64': return False\n"
            "    return True\n"
            "CONSTRAINTS = [is_valid]\n"
            "PR_CELLS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            _, constraints, _mv, _, _, _ = gm.load_model(path)
            self.assertEqual(len(constraints), 1)
            # Forbidden by an explicit return False.
            self.assertFalse(constraints[0]({"OS": "macos", "Arch": "x64"}))
            # Allowed via fall-through return True.
            self.assertTrue(constraints[0]({"OS": "macos", "Arch": "arm"}))
            self.assertTrue(constraints[0]({"OS": "ubuntu", "Arch": "x64"}))
        finally:
            path.unlink(missing_ok=True)


    def test_merge_valid_defaults_to_empty(self) -> None:
        """A model without MERGE_VALID should load with merge_valid=[]."""
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu', 'macos'], 'Arch': ['x64', 'arm']}\n"
            "CONSTRAINTS = []\n"
            "PR_CELLS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            _params, _constraints, merge_valid, _pr, _mq, _json = gm.load_model(path)
            self.assertEqual(merge_valid, [])
        finally:
            path.unlink(missing_ok=True)

    def test_merge_valid_loads_callable(self) -> None:
        """MERGE_VALID predicates should round-trip through load_model unchanged."""
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu', 'macos'], 'Arch': ['x64', 'arm']}\n"
            "CONSTRAINTS = []\n"
            "def merge_valid(c):\n"
            "    if c['OS'] == 'macos' and c['Arch'] == 'x64': return False\n"
            "    return True\n"
            "MERGE_VALID = [merge_valid]\n"
            "PR_CELLS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            _params, _c, merge_valid, _pr, _mq, _json = gm.load_model(path)
            self.assertEqual(len(merge_valid), 1)
            self.assertTrue(callable(merge_valid[0]))
            self.assertFalse(merge_valid[0]({"OS": "macos", "Arch": "x64"}))
            self.assertTrue(merge_valid[0]({"OS": "macos", "Arch": "arm"}))
            self.assertTrue(merge_valid[0]({"OS": "ubuntu", "Arch": "x64"}))
        finally:
            path.unlink(missing_ok=True)

    def test_merge_valid_must_be_callable(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu']}\n"
            "CONSTRAINTS = []\n"
            "MERGE_VALID = ['not callable']\n"
            "PR_CELLS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("MERGE_VALID", str(ctx.exception))
            self.assertIn("callable", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_merge_valid_must_be_a_list(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu']}\n"
            "CONSTRAINTS = []\n"
            "MERGE_VALID = 'not a list'\n"
            "PR_CELLS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("MERGE_VALID", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)


class MergeValidSemanticsTests(unittest.TestCase):
    """
    End-to-end semantics for MERGE_VALID.

    Combos rejected by MERGE_VALID:
      * MUST NOT appear at trigger_level=pr or merge.
      * MUST still appear at nightly (full cartesian product preserved).
    Combos listed in PR_CELLS take precedence — they always run on PR
    even if MERGE_VALID would block them from the pairwise pool.
    Mapping coverage is unaffected: a missing mapping for a MERGE_VALID-
    blocked but otherwise-valid combo still raises in validate_mappings.
    """

    def _write_python_model(self, merge_valid_block: str = "") -> Path:
        return _write_model(
            "PARAMS = {\n"
            "    'OS':        ['ubuntu', 'macos', 'windows'],\n"
            "    'Arch':      ['x64', 'arm'],\n"
            "    'Cloud':     ['aws', 'gcp', 'azure'],\n"
            "    'PyVersion': ['3.11', '3.12', '3.13', '3.14'],\n"
            "    'HatchEnv':  ['test', 'test-pandas'],\n"
            "}\n"
            "def is_valid(c):\n"
            "    if c['OS'] == 'windows' and c['Arch'] == 'arm':\n"
            "        if c['HatchEnv'] == 'test-pandas': return False\n"
            "    return True\n"
            "CONSTRAINTS = [is_valid]\n"
            f"{merge_valid_block}"
            "PR_CELLS = [\n"
            "    {'OS': 'ubuntu',  'Arch': 'x64', 'Cloud': 'aws',\n"
            "     'PyVersion': '3.11', 'HatchEnv': 'test'},\n"
            "    {'OS': 'macos',   'Arch': 'arm', 'Cloud': 'gcp',\n"
            "     'PyVersion': '3.12', 'HatchEnv': 'test-pandas'},\n"
            "    {'OS': 'windows', 'Arch': 'x64', 'Cloud': 'azure',\n"
            "     'PyVersion': '3.14', 'HatchEnv': 'test'},\n"
            "]\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )

    def test_macos_x64_only_at_nightly(self) -> None:
        """Block macos-x64 from merge; nightly must still see it."""
        block = (
            "def merge_valid(c):\n"
            "    if c['OS'] == 'macos' and c['Arch'] == 'x64': return False\n"
            "    return True\n"
            "MERGE_VALID = [merge_valid]\n"
        )
        path = self._write_python_model(block)
        try:
            rows = gm.generate(path, "python")
            mac_x64 = [r for r in rows if r["os"] == "macos-15-intel"]
            self.assertTrue(mac_x64, "macos-x64 must still appear at nightly")
            for r in mac_x64:
                self.assertEqual(
                    r["trigger_level"], "nightly",
                    f"macos-x64 row {r['name']} should be nightly-only "
                    f"under MERGE_VALID, got trigger_level={r['trigger_level']}",
                )
        finally:
            path.unlink(missing_ok=True)

    def test_pr_cells_unaffected_by_merge_valid(self) -> None:
        """PR_CELLS bypass MERGE_VALID — they always run at PR scope."""
        # Block ALL macos via MERGE_VALID; the PR_CELLS macos row should
        # still appear at trigger_level=pr.
        block = (
            "def merge_valid(c):\n"
            "    if c['OS'] == 'macos': return False\n"
            "    return True\n"
            "MERGE_VALID = [merge_valid]\n"
        )
        path = self._write_python_model(block)
        try:
            rows = gm.generate(path, "python")
            mac_pr = [
                r for r in rows
                if "macos" in r["os"] and r["trigger_level"] == "pr"
            ]
            self.assertEqual(
                len(mac_pr), 1,
                f"expected the explicit macOS PR cell to survive MERGE_VALID; "
                f"got {[r['name'] for r in mac_pr]}",
            )
            self.assertEqual(mac_pr[0]["py"], "3.12")
            self.assertEqual(mac_pr[0]["cloud_provider"], "gcp")
        finally:
            path.unlink(missing_ok=True)

    def test_merge_valid_does_not_block_nightly_combos(self) -> None:
        """Combos blocked from merge must appear in the full nightly product."""
        block = (
            "def merge_valid(c):\n"
            "    if c['OS'] == 'macos' and c['Arch'] == 'x64': return False\n"
            "    return True\n"
            "MERGE_VALID = [merge_valid]\n"
        )
        path = self._write_python_model(block)
        try:
            rows = gm.generate(path, "python")
            # macOS-x64 has wheels for 3.11, 3.12, 3.13, 3.14.
            # Without MERGE_VALID nightly emits exactly those rows; with
            # MERGE_VALID they should still appear, just at trigger_level=nightly.
            mac_x64_pys = {r["py"] for r in rows if r["os"] == "macos-15-intel"}
            self.assertEqual(
                mac_x64_pys, {"3.11", "3.12", "3.13", "3.14"},
                f"nightly must cover every PyVersion on macos-x64; got {mac_x64_pys}",
            )
        finally:
            path.unlink(missing_ok=True)

    def test_empty_merge_valid_is_no_op(self) -> None:
        """Adding MERGE_VALID = [] to a model must not change the matrix."""
        without = self._write_python_model("")
        with_empty = self._write_python_model("MERGE_VALID = []\n")
        try:
            rows_a = gm.generate(without, "python")
            rows_b = gm.generate(with_empty, "python")
            self.assertEqual(rows_a, rows_b)
        finally:
            without.unlink(missing_ok=True)
            with_empty.unlink(missing_ok=True)

    def test_merge_valid_predicates_anded(self) -> None:
        """Multiple MERGE_VALID predicates: all must pass for a combo to be in pairwise."""
        block = (
            "def block_x64(c):\n"
            "    if c['OS'] == 'macos' and c['Arch'] == 'x64': return False\n"
            "    return True\n"
            "def block_arm_aws(c):\n"
            "    if c['OS'] == 'macos' and c['Arch'] == 'arm' and c['Cloud'] == 'aws':\n"
            "        return False\n"
            "    return True\n"
            "MERGE_VALID = [block_x64, block_arm_aws]\n"
        )
        path = self._write_python_model(block)
        try:
            rows = gm.generate(path, "python")
            # No macos-x64 should reach merge level (blocked by 1st predicate).
            mac_x64_at_merge = [
                r for r in rows
                if r["os"] == "macos-15-intel" and r["trigger_level"] in ("pr", "merge")
            ]
            self.assertEqual(mac_x64_at_merge, [])
            # No macos-arm + aws should reach merge level (blocked by 2nd predicate),
            # but PR_CELLS uses macos-arm + gcp so the PR cell is unaffected.
            mac_arm_aws_at_merge = [
                r for r in rows
                if r["os"] == "macos-latest" and r["cloud_provider"] == "aws"
                and r["trigger_level"] in ("pr", "merge")
            ]
            self.assertEqual(mac_arm_aws_at_merge, [])
        finally:
            path.unlink(missing_ok=True)

    def test_merge_valid_does_not_affect_mapping_validation(self) -> None:
        """validate_mappings runs over the full constraint-valid set, not the
        MERGE_VALID-restricted set, so a missing mapping for a MERGE_VALID-
        blocked combo still raises."""
        # Pop a mapping for an (OS, Arch) that MERGE_VALID will block, and
        # confirm generate() still raises because validate_mappings sees the
        # combo via the unfiltered cartesian product.
        original = gm.PYTHON_PLATFORM.pop(("macos", "x64"), None)
        block = (
            "def merge_valid(c):\n"
            "    if c['OS'] == 'macos' and c['Arch'] == 'x64': return False\n"
            "    return True\n"
            "MERGE_VALID = [merge_valid]\n"
        )
        path = self._write_python_model(block)
        try:
            with self.assertRaises(RuntimeError) as ctx:
                gm.generate(path, "python")
            self.assertIn("PYTHON_PLATFORM", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)
            if original is not None:
                gm.PYTHON_PLATFORM[("macos", "x64")] = original


# ---------------------------------------------------------------------------
# MERGE_QUEUE_CELLS — loader + end-to-end semantics
# ---------------------------------------------------------------------------

class LoadModelMergeQueueCellsTests(unittest.TestCase):
    """Exercises load_model() MERGE_QUEUE_CELLS handling."""

    def test_mq_cells_default_to_empty(self) -> None:
        """A model without MERGE_QUEUE_CELLS should load with merge_queue_cells=[]."""
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu', 'macos'], 'Arch': ['x64', 'arm']}\n"
            "CONSTRAINTS = []\n"
            "PR_CELLS = []\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            _p, _c, _mv, _pr, mq_cells, _json = gm.load_model(path)
            self.assertEqual(mq_cells, [])
        finally:
            path.unlink(missing_ok=True)

    def test_mq_cell_missing_param_raises(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu'], 'Arch': ['x64'], 'Cloud': ['aws']}\n"
            "CONSTRAINTS = []\n"
            "PR_CELLS = []\n"
            "MERGE_QUEUE_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64'}]\n"  # missing Cloud
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("MERGE_QUEUE_CELLS", str(ctx.exception))
            self.assertIn("Cloud", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_mq_cell_extra_key_raises(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu'], 'Arch': ['x64']}\n"
            "CONSTRAINTS = []\n"
            "PR_CELLS = []\n"
            "MERGE_QUEUE_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64', 'Bogus': 'x'}]\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("Bogus", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)

    def test_mq_cells_must_be_a_list(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu']}\n"
            "CONSTRAINTS = []\n"
            "PR_CELLS = []\n"
            "MERGE_QUEUE_CELLS = 'not a list'\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        try:
            with self.assertRaises(ValueError) as ctx:
                gm.load_model(path)
            self.assertIn("MERGE_QUEUE_CELLS", str(ctx.exception))
        finally:
            path.unlink(missing_ok=True)


class MergeQueueCellsSemanticsTests(unittest.TestCase):
    """
    End-to-end semantics for MERGE_QUEUE_CELLS.

    * Cells appear at trigger_level="merge_queue", never "pr" or "merge".
    * filter_active("merge_queue") returns ONLY merge_queue rows (non-cumulative).
    * Cells are included by filter_active at merge/nightly (cumulative).
    * If a cell is in both PR_CELLS and MERGE_QUEUE_CELLS, PR_CELLS wins (→ "pr").
    * MERGE_QUEUE_CELLS are excluded from the pairwise pool — no duplicate rows.
    * MERGE_VALID does not gate MERGE_QUEUE_CELLS.
    * Empty MERGE_QUEUE_CELLS is a no-op.
    * A MERGE_QUEUE_CELLS cell that violates constraints warns but emits no row.
    """

    def _write_odbc_model(self, mq_block: str = "") -> Path:
        return _write_model(
            "PARAMS = {\n"
            "    'OS':   ['ubuntu', 'macos', 'windows'],\n"
            "    'Arch': ['x64', 'x86', 'arm'],\n"
            "    'Cloud': ['aws', 'gcp', 'azure'],\n"
            "}\n"
            "def is_valid(c):\n"
            "    if c['OS'] == 'ubuntu':\n"
            "        if c['Arch'] == 'arm': return False\n"
            "        if c['Arch'] == 'x86': return False\n"
            "    if c['OS'] == 'macos':\n"
            "        if c['Arch'] == 'x64': return False\n"
            "        if c['Arch'] == 'x86': return False\n"
            "    return True\n"
            "CONSTRAINTS = [is_valid]\n"
            "def merge_valid(c):\n"
            "    if c['OS'] == 'macos': return False\n"
            "    return True\n"
            "MERGE_VALID = [merge_valid]\n"
            "PR_CELLS = [\n"
            "    {'OS': 'ubuntu',  'Arch': 'x64', 'Cloud': 'azure'},\n"
            "    {'OS': 'macos',   'Arch': 'arm', 'Cloud': 'gcp'},\n"
            "    {'OS': 'windows', 'Arch': 'x64', 'Cloud': 'azure'},\n"
            "    {'OS': 'windows', 'Arch': 'x86', 'Cloud': 'aws'},\n"
            "]\n"
            f"{mq_block}"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )

    def test_mq_cells_appear_at_merge_queue_not_pr_or_merge(self) -> None:
        """The MERGE_QUEUE_CELLS cell must have trigger_level='merge_queue', never 'pr' or 'merge'."""
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'windows', 'Arch': 'arm', 'Cloud': 'azure'},\n"
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            rows = gm.generate(path, "odbc")
            # Find the specific MERGE_QUEUE_CELLS-pinned row (windows-arm-azure).
            arm_azure = [
                r for r in rows
                if r.get("driver_artifact") == "Windows ARM64" and r["cloud_provider"] == "azure"
            ]
            self.assertEqual(len(arm_azure), 1, "expected exactly one windows-arm-azure row")
            self.assertEqual(
                arm_azure[0]["trigger_level"], "merge_queue",
                f"MERGE_QUEUE_CELLS cell {arm_azure[0]['name']} should be trigger_level=merge_queue; "
                f"got {arm_azure[0]['trigger_level']}",
            )
        finally:
            path.unlink(missing_ok=True)

    def test_mq_cells_visible_at_push_and_nightly_via_cumulative_filter(self) -> None:
        """filter_active at merge and nightly must include MERGE_QUEUE_CELLS rows."""
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'windows', 'Arch': 'arm', 'Cloud': 'azure'},\n"
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            rows = gm.generate(path, "odbc")
            for level in ("merge", "nightly"):
                at_level = gm.filter_active(rows, level)
                arm_names = [r["name"] for r in at_level if r.get("driver_artifact") == "Windows ARM64"]
                self.assertTrue(
                    arm_names,
                    f"windows-arm (MERGE_QUEUE_CELLS) must appear at {level!r} via cumulative filter",
                )
        finally:
            path.unlink(missing_ok=True)

    def test_mq_filter_returns_only_mq_cells_not_all_pr_rows(self) -> None:
        """filter_active('merge_queue') returns only MERGE_QUEUE_CELLS rows.
        PR rows that are NOT in MERGE_QUEUE_CELLS must not be returned."""
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'windows', 'Arch': 'arm', 'Cloud': 'azure'},\n"
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            rows = gm.generate(path, "odbc")
            at_mq = gm.filter_active(rows, "merge_queue")
            # All returned rows must have merge_queue_cell=True
            for r in at_mq:
                self.assertTrue(
                    r.get("merge_queue_cell"),
                    f"filter_active('merge_queue') returned row {r['name']} without merge_queue_cell=True",
                )
            # PR rows that are NOT in MERGE_QUEUE_CELLS must not appear
            pr_only_names = {
                r["name"] for r in rows
                if r["trigger_level"] == "pr" and not r.get("merge_queue_cell")
            }
            mq_names = {r["name"] for r in at_mq}
            self.assertTrue(
                pr_only_names.isdisjoint(mq_names),
                f"PR-only rows {pr_only_names & mq_names} appeared in merge_queue filter",
            )
        finally:
            path.unlink(missing_ok=True)

    def test_pr_cell_in_mq_cells_appears_at_merge_queue(self) -> None:
        """A cell in both PR_CELLS and MERGE_QUEUE_CELLS must be returned by
        filter_active('merge_queue') even though its trigger_level is 'pr'."""
        # Add ubuntu-x64-azure (which IS in PR_CELLS) to MERGE_QUEUE_CELLS.
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'ubuntu', 'Arch': 'x64', 'Cloud': 'azure'},\n"  # same as PR_CELLS
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            rows = gm.generate(path, "odbc")
            # The row should still have trigger_level="pr" (PR_CELLS wins)
            ubuntu_azure = [
                r for r in rows
                if r.get("driver_artifact") == "Linux x64" and r["cloud_provider"] == "azure"
            ]
            self.assertEqual(len(ubuntu_azure), 1)
            self.assertEqual(ubuntu_azure[0]["trigger_level"], "pr",
                             "PR_CELLS must win trigger_level assignment")
            self.assertTrue(ubuntu_azure[0].get("merge_queue_cell"),
                            "merge_queue_cell must be True for MERGE_QUEUE_CELLS rows")
            # filter_active("merge_queue") must return this row despite trigger_level="pr"
            mq_active = gm.filter_active(rows, "merge_queue")
            linux_in_mq = [r for r in mq_active if r.get("driver_artifact") == "Linux x64"]
            self.assertEqual(
                len(linux_in_mq), 1,
                "ubuntu-x64-azure must appear in filter_active('merge_queue') via merge_queue_cell=True "
                f"even though trigger_level='pr'; mq_active: {[r['name'] for r in mq_active]}",
            )
        finally:
            path.unlink(missing_ok=True)

    def test_pr_cells_override_mq_cells_trigger_level(self) -> None:
        """A cell in both PR_CELLS and MERGE_QUEUE_CELLS gets trigger_level='pr'."""
        # ubuntu-x64-azure is in PR_CELLS; also add it to MERGE_QUEUE_CELLS.
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'ubuntu', 'Arch': 'x64', 'Cloud': 'azure'},\n"
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            rows = gm.generate(path, "odbc")
            ubuntu_azure = [
                r for r in rows
                if r.get("driver_artifact") == "Linux x64" and r["cloud_provider"] == "azure"
            ]
            self.assertEqual(len(ubuntu_azure), 1, "expected exactly one ubuntu-x64-azure row")
            self.assertEqual(
                ubuntu_azure[0]["trigger_level"], "pr",
                "ubuntu-x64-azure is in PR_CELLS; trigger_level must be 'pr'",
            )
            # merge_queue_cell=True is still set, so filter_active("merge_queue") returns it.
            self.assertTrue(ubuntu_azure[0].get("merge_queue_cell"))
        finally:
            path.unlink(missing_ok=True)

    def test_mq_cells_excluded_from_pairwise_no_duplicate_rows(self) -> None:
        """No duplicate rows for a cell that is in MERGE_QUEUE_CELLS."""
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'windows', 'Arch': 'arm', 'Cloud': 'azure'},\n"
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            rows = gm.generate(path, "odbc")
            arm_azure = [
                r for r in rows
                if r.get("driver_artifact") == "Windows ARM64" and r["cloud_provider"] == "azure"
            ]
            self.assertEqual(
                len(arm_azure), 1,
                f"expected exactly one windows-arm-azure row; got {len(arm_azure)} "
                f"(pairwise must not also select this MERGE_QUEUE_CELLS cell)",
            )
        finally:
            path.unlink(missing_ok=True)

    def test_mq_cells_not_gated_by_merge_valid(self) -> None:
        """MERGE_QUEUE_CELLS bypass MERGE_VALID — macOS blocked from pairwise still runs via MQ."""
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'macos', 'Arch': 'arm', 'Cloud': 'aws'},\n"
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            rows = gm.generate(path, "odbc")
            mac_aws = [
                r for r in rows
                if r.get("driver_artifact") == "macOS ARM64" and r["cloud_provider"] == "aws"
            ]
            self.assertEqual(len(mac_aws), 1, "macos-arm-aws via MERGE_QUEUE_CELLS must appear despite MERGE_VALID blocking macOS from pairwise")
            self.assertEqual(mac_aws[0]["trigger_level"], "merge_queue")
        finally:
            path.unlink(missing_ok=True)

    def test_empty_mq_cells_is_no_op(self) -> None:
        """Adding MERGE_QUEUE_CELLS = [] must not change the matrix."""
        without = self._write_odbc_model("")
        with_empty = self._write_odbc_model("MERGE_QUEUE_CELLS = []\n")
        try:
            rows_a = gm.generate(without, "odbc")
            rows_b = gm.generate(with_empty, "odbc")
            self.assertEqual(rows_a, rows_b)
        finally:
            without.unlink(missing_ok=True)
            with_empty.unlink(missing_ok=True)

    def test_mq_cell_violating_constraint_warns_no_row(self) -> None:
        """A MERGE_QUEUE_CELLS cell that violates constraints warns and emits no row."""
        # macos-x64 is forbidden by is_valid (ODBC model).
        mq = (
            "MERGE_QUEUE_CELLS = [\n"
            "    {'OS': 'macos', 'Arch': 'x64', 'Cloud': 'aws'},\n"  # violates is_valid
            "]\n"
        )
        path = self._write_odbc_model(mq)
        try:
            buf = io.StringIO()
            with redirect_stderr(buf):
                rows = gm.generate(path, "odbc")
            self.assertIn("violates constraints", buf.getvalue())
            # No row for the forbidden combo must be emitted.
            mac_x64 = [r for r in rows if r.get("driver_artifact") == "macOS x64"]
            self.assertEqual(mac_x64, [])
        finally:
            path.unlink(missing_ok=True)


class BlockListShapeTests(unittest.TestCase):
    """
    Static-AST guard: every model's is_valid() must be a pure block-list.

    Discipline:
      * Every `return` inside the function is either `return False` or
        `return True` — never `return <expression>`. An expression-return
        is how allow-list creep enters (e.g. `return c["X"] in (...)`),
        which silently drops new PARAMS values.
      * The function ends with `return True` (the fall-through allow).
        Every other `return` is `return False` (an early-exit forbid).

    Catches drift-inducing patterns at PR-review time instead of at
    next-CPython-release time.
    """

    MODELS = ["core", "core_fips", "odbc", "odbc_reference", "python"]

    def _is_valid_function(self, model_name: str):
        import ast
        path = gm.MODELS_DIR / f"{model_name}.py"
        tree = ast.parse(path.read_text())
        funcs = [n for n in tree.body
                 if isinstance(n, ast.FunctionDef) and n.name == "is_valid"]
        self.assertEqual(
            len(funcs), 1,
            f"{path}: expected exactly one top-level `is_valid` function; got {len(funcs)}",
        )
        return path, funcs[0]

    def test_returns_only_bool_literals(self) -> None:
        import ast
        for model in self.MODELS:
            with self.subTest(model=model):
                path, fn = self._is_valid_function(model)
                for node in ast.walk(fn):
                    if not isinstance(node, ast.Return):
                        continue
                    self.assertIsInstance(
                        node.value, ast.Constant,
                        f"{path}:{node.lineno} `return <expression>` violates "
                        f"block-list discipline (returns must be `return False` "
                        f"or `return True`)",
                    )
                    self.assertIsInstance(
                        node.value.value, bool,
                        f"{path}:{node.lineno} `return` value is "
                        f"{node.value.value!r}, expected bool literal",
                    )

    def test_only_trailing_return_true(self) -> None:
        import ast
        for model in self.MODELS:
            with self.subTest(model=model):
                path, fn = self._is_valid_function(model)
                # Last top-level statement must be `return True`.
                last = fn.body[-1]
                self.assertIsInstance(
                    last, ast.Return,
                    f"{path}:{fn.name} must end with `return True`",
                )
                self.assertTrue(
                    isinstance(last.value, ast.Constant) and last.value.value is True,
                    f"{path}:{last.lineno} trailing return must be `return True`",
                )
                # All other returns must be `return False` (early-exit forbids).
                for node in ast.walk(fn):
                    if not isinstance(node, ast.Return) or node is last:
                        continue
                    self.assertTrue(
                        isinstance(node.value, ast.Constant) and node.value.value is False,
                        f"{path}:{node.lineno} early `return True` short-circuits "
                        f"later forbidding rules — use `return False` to block "
                        f"specific combos and let the trailing `return True` allow "
                        f"by default",
                    )


class MacosNightlyOnlyTests(unittest.TestCase):
    """Every matrix driver defers macOS hosts to the nightly cartesian product."""

    MODELS = ["core", "core_fips", "odbc", "odbc_reference", "python", "dotnet"]

    def test_macos_cells_are_nightly_only(self) -> None:
        for driver in self.MODELS:
            with self.subTest(driver=driver):
                rows = gm.generate(gm.MODELS_DIR / f"{driver}.py", driver)
                macos = [r for r in rows if "macos" in str(r.get("os", ""))]
                self.assertTrue(macos, f"{driver} must still have macOS nightly cells")
                for r in macos:
                    self.assertEqual(
                        r["trigger_level"],
                        "nightly",
                        f"{driver} {r.get('name')} should be nightly-only, "
                        f"got {r['trigger_level']}",
                    )
                for level in ("pr", "merge_queue", "merge"):
                    leaked = [
                        r.get("name")
                        for r in gm.filter_active(rows, level)
                        if "macos" in str(r.get("os", ""))
                    ]
                    self.assertFalse(
                        leaked,
                        f"{driver} macOS must not run at {level}; got {leaked}",
                    )


class ApplyConstraintsTests(unittest.TestCase):
    """
    apply_constraints just runs every predicate over the combo and ANDs the
    results. These tests lock in the contract: True iff every predicate
    returns True; an empty constraint list always passes.
    """

    def test_empty_constraints_passes(self) -> None:
        self.assertTrue(gm.apply_constraints({"OS": "macos"}, []))

    def test_single_predicate(self) -> None:
        # Block-list predicate: forbid macos+x64, allow everything else.
        c = lambda x: False if x["OS"] == "macos" and x["Arch"] == "x64" else True
        self.assertTrue(gm.apply_constraints({"OS": "macos", "Arch": "arm"}, [c]))
        self.assertFalse(gm.apply_constraints({"OS": "macos", "Arch": "x64"}, [c]))
        # Non-macos: predicate falls through to True.
        self.assertTrue(gm.apply_constraints({"OS": "ubuntu", "Arch": "x64"}, [c]))

    def test_multi_clause_predicate(self) -> None:
        # Forbidden combo: windows + arm + 3.10. Anything else → True.
        c = lambda x: (
            False
            if x["OS"] == "windows" and x["Arch"] == "arm" and x["PyVersion"] == "3.10"
            else True
        )
        self.assertFalse(gm.apply_constraints(
            {"OS": "windows", "Arch": "arm", "PyVersion": "3.10"}, [c],
        ))
        self.assertTrue(gm.apply_constraints(
            {"OS": "windows", "Arch": "arm", "PyVersion": "3.11"}, [c],
        ))
        # Antecedent doesn't match → fall through to True.
        self.assertTrue(gm.apply_constraints(
            {"OS": "windows", "Arch": "x64", "PyVersion": "3.10"}, [c],
        ))
        self.assertTrue(gm.apply_constraints(
            {"OS": "ubuntu", "Arch": "arm", "PyVersion": "3.10"}, [c],
        ))

    def test_all_predicates_must_pass(self) -> None:
        # Two block-list predicates: each independently forbids one combo.
        c1 = lambda x: False if x["OS"] == "macos" and x["Arch"] == "x64" else True
        c2 = lambda x: False if x["Arch"] == "x64" else True
        self.assertFalse(gm.apply_constraints({"OS": "ubuntu", "Arch": "x64"}, [c1, c2]))
        self.assertTrue(gm.apply_constraints({"OS": "macos", "Arch": "arm"}, [c1, c2]))


# ---------------------------------------------------------------------------
# Generator end-to-end
# ---------------------------------------------------------------------------

ODBC_PATH = gm.MODELS_DIR / "odbc.py"
PYTHON_PATH = gm.MODELS_DIR / "python.py"
CORE_PATH = gm.MODELS_DIR / "core.py"
CORE_FIPS_PATH = gm.MODELS_DIR / "core_fips.py"
ODBC_REFERENCE_PATH = gm.MODELS_DIR / "odbc_reference.py"
DOTNET_PATH = gm.MODELS_DIR / "dotnet.py"
SF_CORE_CARGO_TOML = gm.REPO_ROOT / "sf_core" / "Cargo.toml"


class CoreCiFeaturesTests(unittest.TestCase):
    def test_ci_all_non_fips_contains_every_non_fips_feature(self) -> None:
        features = tomllib.loads(SF_CORE_CARGO_TOML.read_text())["features"]
        actual = set(features["ci-all-non-fips"])
        expected = set(features) - {"default", "fips", "ci-all-non-fips"}
        self.assertEqual(actual, expected)


class OdbcMatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(ODBC_PATH, "odbc")

    def test_pr_has_linux_and_windows_platforms(self) -> None:
        pr_artifacts = {r["driver_artifact"] for r in self.gha if r["trigger_level"] == "pr"}
        self.assertEqual(
            pr_artifacts,
            {"Linux x64", "Windows x64", "Windows x86"},
        )

    def test_windows_x86_present(self) -> None:
        x86_rows = [r for r in self.gha if r.get("driver_artifact") == "Windows x86"]
        self.assertTrue(x86_rows, "expected at least one Windows x86 ODBC cell")
        for r in x86_rows:
            self.assertEqual(r["driver_lib"], "sfodbc32.dll")
            self.assertEqual(r["msvc_arch"], "x86")
            self.assertEqual(r["vcpkg_triplet"], "x86-windows")
            self.assertEqual(r["os"], "windows-latest")

    def test_windows_x64_has_vcpkg_triplet(self) -> None:
        # Regression test: test-odbc.yml's vcpkg install step uses
        # ${{ matrix.vcpkg_triplet }} with no fallback. Every windows-x64
        # ODBC cell must carry vcpkg_triplet=x64-windows or vcpkg install
        # fails with "expected a triplet name here".
        x64_rows = [r for r in self.gha if r.get("driver_artifact") == "Windows x64"]
        self.assertTrue(x64_rows, "expected at least one Windows x64 ODBC cell")
        for r in x64_rows:
            self.assertEqual(r["vcpkg_triplet"], "x64-windows", r["name"])

    def test_json_variant_present(self) -> None:
        json_rows = [r for r in self.gha if r.get("result_format") == "json"]
        self.assertEqual(len(json_rows), 1)
        r = json_rows[0]
        self.assertEqual(r["os"], "ubuntu-latest")
        self.assertEqual(r["cloud_provider"], "aws")
        self.assertEqual(r["driver_artifact"], "Linux x64")

    def test_ubuntu_linux_present_at_merge_queue(self) -> None:
        # ubuntu-x64-aws is the MERGE_QUEUE_CELLS cell — same as PR_CELLS,
        # most common path. Gets trigger_level="pr" + merge_queue_cell=True.
        mq_rows = gm.filter_active(self.gha, "merge_queue")
        linux_mq = [
            r for r in mq_rows
            if r.get("driver_artifact") == "Linux x64" and not r.get("result_format")
        ]
        self.assertEqual(
            len(linux_mq), 1,
            "expected exactly one default-format Linux x64 row in "
            f"filter_active('merge_queue'); got: {[r['name'] for r in mq_rows]}",
        )
        self.assertEqual(linux_mq[0]["cloud_provider"], "aws")
        self.assertTrue(linux_mq[0].get("merge_queue_cell"))

    def test_merge_queue_rows(self) -> None:
        # One Linux and one Windows lane on aws, plus the Linux json variant.
        mq_names = sorted(r["name"] for r in gm.filter_active(self.gha, "merge_queue"))
        self.assertEqual(mq_names, ["ubuntu-x64-aws", "ubuntu-x64-aws-json", "windows-x64-aws"])

    def test_windows_merge_queue_row_enables_cpp_harness_build(self) -> None:
        # build_odbc_tests_cpp in _test-odbc.yml runs only when the build
        # matrix carries a vcpkg_triplet, i.e. when a Windows lane is active.
        matrix = gm.build_matrix("odbc", "merge_group")
        self.assertIn("vcpkg_triplet", json.dumps(matrix))
        self.assertEqual(sorted(e["name"] for e in matrix), ["Linux x64", "Windows x64"])

    def test_json_variant_is_merge_queue_cell(self) -> None:
        json_rows = [r for r in self.gha if r.get("result_format") == "json"]
        self.assertEqual(len(json_rows), 1)
        r = json_rows[0]
        self.assertEqual(r["trigger_level"], "merge_queue")
        self.assertTrue(r.get("merge_queue_cell"))
        self.assertNotIn(r, gm.filter_active(self.gha, "pr"))
        for level in ("merge_queue", "merge", "nightly"):
            self.assertIn(r, gm.filter_active(self.gha, level), level)


def _workflow_job(workflow: str, job: str) -> str:
    lines = workflow.splitlines()
    start = next(i for i, line in enumerate(lines) if line == f"  {job}:")
    end = len(lines)
    for i in range(start + 1, len(lines)):
        line = lines[i]
        if (
            line.startswith("  ")
            and not line.startswith("   ")
            and line.endswith(":")
            and not line.startswith("  #")
        ):
            end = i
            break
    return "\n".join(lines[start:end])


def _matrix_include_rows(job_text: str) -> list[dict[str, str]]:
    rows: list[dict[str, str]] = []
    current: dict[str, str] | None = None
    in_include = False
    item_indent: int | None = None
    for line in job_text.splitlines():
        stripped = line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        indent = len(line) - len(line.lstrip(" "))
        if stripped == "include:":
            in_include = True
            continue
        if not in_include:
            continue
        if item_indent is not None and indent < item_indent:
            break
        if stripped.startswith("- "):
            if current is not None:
                rows.append(current)
            item_indent = indent
            key, value = stripped[2:].split(":", 1)
            current = {key.strip(): value.strip().strip("\"'")}
            continue
        if current is None:
            continue
        key, value = stripped.split(":", 1)
        current[key.strip()] = value.strip().strip("\"'")
    if current is not None:
        rows.append(current)
    return rows


class PythonMatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(PYTHON_PATH, "python")

    def test_coverage_plan_uses_pr_cells_across_matrix_levels(self) -> None:
        pr = gm.filter_active(self.gha, "pr")
        eligible, expected = python_coverage_plan.coverage_plan(pr, self.gha)
        self.assertTrue(eligible)
        self.assertTrue(expected)
        self.assertEqual(expected, sorted(python_coverage_plan.artifact_name(row) for row in pr))
        for level in ("merge", "nightly"):
            self.assertEqual(
                python_coverage_plan.coverage_plan(gm.filter_active(self.gha, level), self.gha),
                (True, expected),
            )
        self.assertFalse(
            python_coverage_plan.coverage_plan(gm.filter_active(self.gha, "merge_queue"), self.gha)[0]
        )

    def test_coverage_plan_rejects_missing_or_changed_cells(self) -> None:
        rows = gm.filter_active(self.gha, "pr")
        self.assertFalse(python_coverage_plan.coverage_plan(rows[1:], self.gha)[0])
        changed = [dict(row) for row in rows]
        changed[0]["cloud_provider"] = "other"
        self.assertFalse(python_coverage_plan.coverage_plan(changed, self.gha)[0])

    def test_nightly_coverage_plan_requires_every_cell_with_distinct_names(self) -> None:
        eligible, nightly = python_coverage_plan.coverage_plan(self.gha, self.gha, nightly=True)
        self.assertTrue(eligible)
        self.assertEqual(len(nightly), len(self.gha))
        self.assertTrue(all(name.startswith("coverage-nightly-python-") for name in nightly))
        baseline = python_coverage_plan.coverage_plan(self.gha, self.gha)[1]
        self.assertTrue(set(nightly).isdisjoint(baseline))
        for level in ("pr", "merge", "merge_queue"):
            self.assertFalse(python_coverage_plan.coverage_plan(gm.filter_active(self.gha, level), self.gha, nightly=True)[0])

    def test_nightly_coverage_plan_cli_only_emits_full_scope_on_main(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            baseline = root / "python-coverage-plan.json"
            nightly = root / "python-nightly-coverage-plan.json"
            for event, ref, expected in (
                ("schedule", "refs/heads/main", True),
                ("workflow_dispatch", "refs/heads/main", True),
                ("pull_request", "refs/pull/1/merge", False),
                ("workflow_dispatch", "refs/heads/feature", False),
                ("push", "refs/heads/main", False),
            ):
                if nightly.exists():
                    nightly.unlink()
                env = dict(os.environ, ACTIVE_MATRIX=json.dumps(self.gha), GITHUB_EVENT_NAME=event, GITHUB_REF=ref)
                result = subprocess.run(
                    [sys.executable, str(Path(__file__).parent / "python_coverage_plan.py"), str(baseline), str(nightly)],
                    env=env, capture_output=True, text=True, check=True,
                )
                with self.subTest(event=event, ref=ref):
                    self.assertIn("eligible=true\n", result.stdout)
                    self.assertIn("nightly-eligible=" + str(expected).lower(), result.stdout)
                    self.assertEqual(nightly.exists(), expected)
                    self.assertEqual(len(json.loads(baseline.read_text())["artifacts"]), len(gm.filter_active(self.gha, "pr")))
                    if expected:
                        self.assertEqual(len(json.loads(nightly.read_text())["artifacts"]), len(self.gha))

    def test_sdist_py_has_no_wheel_artifact(self) -> None:
        offenders = [
            r for r in self.gha
            if r["py"] in gm.SDIST_PY and r.get("wheel_artifact")
        ]
        self.assertEqual(offenders, [])

    def test_freethreading_pr_cell_installs_from_wheel(self) -> None:
        rows = [
            r for r in gm.filter_active(self.gha, "pr")
            if r["py"] == "3.15t" and not r.get("result_format")
        ]
        by_env = {r["hatch_env"]: r for r in rows}
        self.assertEqual(set(by_env), {"test", "test-native-arrow", "test-pandas"})
        for row in by_env.values():
            self.assertEqual(row["os"], "ubuntu-latest")
            self.assertEqual(row["cloud_provider"], "aws")
            self.assertEqual(row["wheel_artifact"], "manylinux_x86_64")

    def test_no_python_310(self) -> None:
        offenders = [r for r in self.gha if r["py"] == "3.10"]
        self.assertEqual(
            offenders, [],
            "Python 3.10 was dropped; the matrix floor is 3.11",
        )

    def test_pr_ubuntu_test_cell_is_py311(self) -> None:
        rows = [
            (r["os"], r["py"], r["cloud_provider"], r["hatch_env"])
            for r in gm.filter_active(self.gha, "pr")
            if r["os"] == "ubuntu-latest"
            and r["hatch_env"] == "test"
            and not r.get("result_format")
        ]
        self.assertIn(("ubuntu-latest", "3.11", "gcp", "test"), rows)
        self.assertNotIn(("ubuntu-latest", "3.13", "aws", "test"), rows)
        self.assertNotIn(("ubuntu-latest", "3.15", "aws", "test"), rows)

    def test_compare_results_pairs_with_a_pr_cell(self) -> None:
        workflow = (gm.REPO_ROOT / ".github" / "workflows" / "test-python.yml").read_text()
        compare_rows = _matrix_include_rows(_workflow_job(workflow, "python_compare_results"))
        reference_rows = _matrix_include_rows(_workflow_job(workflow, "python_tests_reference"))
        pr_cells = {
            (r["os"], r["py"], r["cloud_provider"], r["hatch_env"])
            for r in gm.filter_active(self.gha, "pr")
            if not r.get("result_format")
        }
        self.assertTrue(compare_rows)
        self.assertEqual(
            {ref["cloud_provider"] for ref in reference_rows},
            {"aws"},
            "reference tests exercise hybrid tables, which the GCP test account does not support",
        )
        for row in compare_rows:
            self.assertIn(
                (row["os"], row["py"], row["cloud_provider"], row["hatch_env"]),
                pr_cells,
            )
            paired = [
                ref
                for ref in reference_rows
                if ref["hatch_env"] == row["ref_hatch_env"]
                and ref["os"] == row["os"]
                and ref["py"] == row["py"]
                and ref["cloud_provider"] == row["cloud_provider"]
            ]
            self.assertEqual(len(paired), 1, row)
        self.assertEqual(
            {(ref["os"], ref["py"], ref["cloud_provider"]) for ref in reference_rows},
            {(row["os"], row["py"], row["cloud_provider"]) for row in compare_rows},
        )

    def test_macos_x64_present(self) -> None:
        # Regression test: macOS Intel (macos-15-intel runner) coverage must
        # remain in the matrix. Drop this row from PYTHON_PLATFORM and the
        # release-build / nightly coverage gap reopens (see PR #1084 review).
        intel_rows = [r for r in self.gha if r["os"] == "macos-15-intel"]
        self.assertTrue(intel_rows, "expected macos-15-intel cells in the python matrix")
        for r in intel_rows:
            self.assertIn(r["py"], {"3.11", "3.12", "3.13", "3.14", "3.14t", "3.15", "3.15t"})
            self.assertEqual(r.get("wheel_artifact"), "macosx_x86_64", r["name"])

    def test_windows_arm_at_merge_scope(self) -> None:
        # Regression test for the routing-aware pairwise solver. Without it,
        # the abstract pairwise solver picks windows-arm × py3.13/3.14 (which
        # have no wheel) to cover (windows, arm) pairs; those rows get
        # dropped at row-build time, leaving zero windows-arm cells at merge
        # level (only nightly). The routing-aware predicate restricts the
        # candidate pool to combos that actually emit a row, so windows-arm
        # gets a real merge-level cell.
        warm_at_merge = [
            r for r in self.gha
            if r["os"] == "windows-11-arm"
            and r["trigger_level"] in ("pr", "merge")
        ]
        self.assertTrue(
            warm_at_merge,
            "expected windows-11-arm cells at pr+merge scope; "
            "if missing, the pairwise solver may have regressed to the "
            "non-routing-aware path that picks routing-invalid combos.",
        )

    def test_windows_arm_excludes_test_pandas(self) -> None:
        # Regression test for the python.py constraint
        #     IF [OS] = "windows" AND [Arch] = "arm" THEN [HatchEnv] <> "test-pandas"
        # pyarrow has no win_arm64 wheel for the Python versions we test, so
        # uv source-builds it on the windows-11-arm runner. The build needs
        # Apache Arrow C++ libs which aren't installed there; CMake fails at
        # find_package(Arrow). See run 25662523089 / job 75331063502.
        # The `test` hatch env is unaffected (no pyarrow dep).
        offenders = [
            r for r in self.gha
            if r["os"] == "windows-11-arm" and r["hatch_env"] == "test-pandas"
        ]
        self.assertEqual(
            offenders, [],
            "windows-11-arm + test-pandas cells must be pruned from the matrix "
            f"(pyarrow has no win_arm64 wheel); got: {offenders}",
        )

    def test_wheel_artifact_only_when_built(self) -> None:
        # Reverse-lookup the (os, arch) producing this wheel artifact name.
        artifact_to_pair = {p["wheel_artifact"]: pair for pair, p in gm.PYTHON_PLATFORM.items()}
        for r in self.gha:
            artifact = r.get("wheel_artifact")
            if not artifact:
                continue
            pair = artifact_to_pair[artifact]
            self.assertIn(
                r["py"],
                gm.PYTHON_PLATFORM[pair]["wheels"],
                f"row {r['name']} has wheel_artifact {artifact} but py{r['py']} "
                f"isn't in PYTHON_PLATFORM[{pair}]['wheels']",
            )

    def test_json_variants_present(self) -> None:
        json_rows = [r for r in self.gha if r.get("result_format") == "json"]
        envs = {r["hatch_env"] for r in json_rows}
        self.assertEqual(envs, {"test", "test-pandas"})
        for r in json_rows:
            self.assertEqual(r["py"], "3.13")
            self.assertEqual(r["os"], "ubuntu-latest")
            self.assertEqual(r["cloud_provider"], "aws")

    def test_json_variant_runs_on_pr_gate(self) -> None:
        pr_json_rows = [
            r for r in self.gha
            if r.get("result_format") == "json" and r["trigger_level"] == "pr"
        ]
        self.assertEqual(
            {r["hatch_env"] for r in pr_json_rows}, {"test", "test-pandas"},
            f"expected both json cells at trigger_level='pr'; got: "
            f"{[r['name'] for r in self.gha if r.get('result_format') == 'json']}",
        )

    def test_required_keys_on_every_row(self) -> None:
        required = {"name", "os", "cloud_provider", "trigger_level", "py", "hatch_env"}
        for r in self.gha:
            missing = required - r.keys()
            self.assertFalse(missing, f"row {r} missing keys {missing}")

    def test_ubuntu_linux_present_at_merge_queue(self) -> None:
        mq_rows = gm.filter_active(self.gha, "merge_queue")
        ubuntu_mq = [
            r for r in mq_rows
            if r["os"] == "ubuntu-latest"
            and r["cloud_provider"] == "aws"
            and r["py"] == "3.13"
            and r["hatch_env"] == "test"
        ]
        self.assertEqual(
            len(ubuntu_mq), 1,
            "expected exactly one ubuntu-x64-aws-3.13-test row in filter_active('merge_queue'); "
            f"got merge_queue rows: {[r['name'] for r in mq_rows]}",
        )
        self.assertTrue(ubuntu_mq[0].get("merge_queue_cell"))

    def test_merge_queue_rows(self) -> None:
        mq = sorted(
            (r["os"], r["py"], r["cloud_provider"], r["hatch_env"])
            for r in gm.filter_active(self.gha, "merge_queue")
        )
        self.assertEqual(mq, [
            ("ubuntu-latest", "3.13", "aws", "test"),
            ("ubuntu-latest", "3.13", "aws", "test-native-arrow"),
            ("ubuntu-latest", "3.13", "aws", "test-pandas"),
            ("windows-11-arm", "3.11", "gcp", "test"),
        ])

    def test_merge_queue_builds_windows_arm_wheel(self) -> None:
        self.assertEqual(
            gm.build_targets("python", "merge_group"),
            {"linux_x86": ["3.13"], "windows_arm": ["3.11"]},
        )

    def test_native_arrow_is_one_linux_cell(self) -> None:
        # Ubuntu x64 AWS runs the full suite with use_core_arrow for 3.13
        # and 3.15t. 3.13 is also on the merge queue.
        native = [r for r in self.gha if r["hatch_env"] == "test-native-arrow"]
        self.assertEqual(sorted(r["py"] for r in native), ["3.13", "3.15t"])
        for r in native:
            self.assertEqual(r["os"], "ubuntu-latest", r["name"])
            self.assertEqual(r["cloud_provider"], "aws", r["name"])
            self.assertEqual(r["trigger_level"], "pr", r["name"])
            self.assertIsNone(r.get("result_format"), r["name"])
        py313 = next(r for r in native if r["py"] == "3.13")
        self.assertTrue(py313.get("merge_queue_cell"))
        py315t = next(r for r in native if r["py"] == "3.15t")
        self.assertFalse(py315t.get("merge_queue_cell"))
        mq_native = [
            r for r in gm.filter_active(self.gha, "merge_queue")
            if r["hatch_env"] == "test-native-arrow"
        ]
        self.assertEqual([r["py"] for r in mq_native], ["3.13"])

    def test_macos_python_is_nightly_only(self) -> None:
        macos_runners = {"macos-latest", "macos-15-intel"}
        macos = [r for r in self.gha if r["os"] in macos_runners]
        self.assertTrue(macos, "expected macOS rows in the python nightly cartesian product")
        for r in macos:
            self.assertEqual(
                r["trigger_level"],
                "nightly",
                f"{r['name']} should be nightly-only, got {r['trigger_level']}",
            )
        for level in ("pr", "merge_queue", "merge"):
            active = {r["os"] for r in gm.filter_active(self.gha, level)}
            self.assertTrue(
                active.isdisjoint(macos_runners),
                f"macOS Python must not run at {level}; got {sorted(active & macos_runners)}",
            )
        self.assertNotIn("macos_arm", gm.build_targets("python", "push"))
        self.assertNotIn("macos_x86", gm.build_targets("python", "push"))


class CoreMatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(CORE_PATH, "core")

    def test_comparison_coverage_plan_uses_the_ubuntu_pr_cell(self) -> None:
        expected = ["coverage-rust-ubuntu-x64-aws"]
        for level in ("pr", "merge_queue", "merge", "nightly"):
            with self.subTest(level=level):
                eligible, artifacts = rust_coverage_plan.coverage_plan(
                    gm.filter_active(self.gha, level), self.gha
                )
                self.assertTrue(eligible)
                self.assertEqual(artifacts, expected)

    def test_coverage_plan_rejects_missing_changed_or_duplicate_cells(self) -> None:
        rows = gm.filter_active(self.gha, "pr")
        self.assertFalse(rust_coverage_plan.coverage_plan(rows[1:], self.gha)[0])
        changed = [dict(row) for row in rows]
        changed[0]["cargo_flags"] = "--all-features"
        self.assertFalse(rust_coverage_plan.coverage_plan(changed, self.gha)[0])
        changed[0] = dict(rows[0], cloud_provider="azure")
        self.assertFalse(rust_coverage_plan.coverage_plan(changed, self.gha)[0])
        with self.assertRaisesRegex(ValueError, "must be unique"):
            rust_coverage_plan.coverage_plan(rows + [rows[0]], self.gha)

    def test_nightly_coverage_plan_requires_all_six_unix_cells(self) -> None:
        eligible, artifacts = rust_coverage_plan.coverage_plan(
            self.gha, self.gha, nightly=True
        )
        self.assertTrue(eligible)
        self.assertEqual(
            set(artifacts),
            {
                "coverage-nightly-rust-" + platform + "-" + cloud
                for platform in ("ubuntu-x64", "macos-arm")
                for cloud in ("aws", "gcp", "azure")
            },
        )
        baseline = rust_coverage_plan.coverage_plan(self.gha, self.gha)[1]
        self.assertTrue(set(artifacts).isdisjoint(baseline))
        for row in self.gha:
            if row.get("coverage"):
                with self.subTest(platform=row["name"], cloud=row["cloud_provider"]):
                    active = [other for other in self.gha if other != row]
                    self.assertFalse(
                        rust_coverage_plan.coverage_plan(active, self.gha, nightly=True)[0]
                    )

    def test_coverage_plan_cli_only_emits_nightly_reports_on_main(self) -> None:
        for event, ref, level, eligible, nightly_eligible in (
            ("pull_request", "refs/pull/1/merge", "pr", True, False),
            ("pull_request", "refs/pull/1/merge", "nightly", True, False),
            ("merge_group", "refs/heads/gh-readonly-queue/main/pr-1", "merge_queue", True, False),
            ("push", "refs/heads/main", "merge", True, False),
            ("schedule", "refs/heads/main", "nightly", True, True),
            ("workflow_dispatch", "refs/heads/main", "nightly", True, True),
            ("workflow_dispatch", "refs/heads/main", "pr", True, False),
            ("workflow_dispatch", "refs/heads/feature", "nightly", True, False),
        ):
            with (
                self.subTest(event=event, ref=ref, level=level),
                tempfile.TemporaryDirectory() as directory,
            ):
                baseline = Path(directory) / "rust-coverage-plan.json"
                nightly = Path(directory) / "rust-nightly-coverage-plan.json"
                env = dict(
                    os.environ,
                    ACTIVE_MATRIX=json.dumps(gm.filter_active(self.gha, level)),
                    GITHUB_EVENT_NAME=event,
                    GITHUB_REF=ref,
                )
                result = subprocess.run(
                    [sys.executable, str(Path(__file__).parent / "rust_coverage_plan.py"), str(baseline), str(nightly)],
                    env=env, capture_output=True, text=True, check=True,
                )
                self.assertIn("eligible=" + str(eligible).lower() + "\n", result.stdout)
                self.assertIn("nightly-eligible=" + str(nightly_eligible).lower(), result.stdout)
                self.assertEqual(baseline.exists(), eligible)
                self.assertEqual(nightly.exists(), nightly_eligible)
                if eligible:
                    self.assertEqual(len(json.loads(baseline.read_text())["artifacts"]), 1)
                if nightly_eligible:
                    self.assertEqual(len(json.loads(nightly.read_text())["artifacts"]), 6)

    def test_comparison_report_precedes_nightly_only_tests(self) -> None:
        workflow = (gm.REPO_ROOT / ".github/workflows/test-rust-core.yml").read_text()
        proxy = workflow.index("- name: Run live-proxy e2e tests")
        snapshot = workflow.index("- name: Generate PR-comparable lcov coverage report")
        long_tests = workflow.index("- name: Run long-running tests")
        full_report = workflow.index("- name: Generate lcov coverage report")
        self.assertLess(proxy, snapshot)
        self.assertLess(snapshot, long_tests)
        self.assertLess(long_tests, full_report)
        self.assertIn("path: coverage-pr/lcov.info", workflow)
        self.assertIn("name: nightly-rust-${{ matrix.name }}-${{ matrix.cloud_provider }}", workflow)

    def test_pr_has_linux_and_windows_cells(self) -> None:
        names = {r["name"] for r in self.gha if r["trigger_level"] == "pr"}
        self.assertEqual(
            names,
            {"ubuntu-x64", "windows-arm-nonfips", "windows-x86"},
        )

    def test_pr_cells_pinned_to_aws(self) -> None:
        # PR and merge-queue cells run on `aws` only. Other clouds
        # (gcp, azure) appear at pairwise / nightly trigger levels.
        for r in self.gha:
            if r["trigger_level"] in ("pr", "merge_queue"):
                self.assertEqual(
                    r["cloud_provider"], "aws",
                    f"row {r['name']} at trigger {r['trigger_level']!r} "
                    f"must be aws-pinned (got {r['cloud_provider']!r})",
                )

    def test_coverage_only_on_unix(self) -> None:
        cov_runners = {r["os"] for r in self.gha if r.get("coverage")}
        self.assertEqual(cov_runners, {"ubuntu-latest", "macos-latest"})
        for r in self.gha:
            if r["os"] in ("windows-11-arm", "windows-latest"):
                self.assertFalse(r["coverage"], r["name"])

    def test_targets_for_windows_only(self) -> None:
        targets = {r["name"]: r.get("cargo_target") for r in self.gha}
        self.assertEqual(targets["ubuntu-x64"], None)
        self.assertEqual(targets["macos-arm"], None)
        self.assertEqual(targets["windows-arm-nonfips"], "aarch64-pc-windows-msvc")
        self.assertEqual(targets["windows-x86"], "i686-pc-windows-msvc")

    def test_msvc_arch_for_windows_only(self) -> None:
        msvc = {r["name"]: r.get("msvc_arch") for r in self.gha}
        self.assertEqual(msvc["ubuntu-x64"], None)
        self.assertEqual(msvc["macos-arm"], None)
        self.assertEqual(msvc["windows-arm-nonfips"], "arm64")
        self.assertEqual(msvc["windows-x86"], "x86")

    def test_cargo_flags_per_platform(self) -> None:
        flags = {r["name"]: r["cargo_flags"] for r in self.gha}
        self.assertEqual(flags["ubuntu-x64"], "--features ci-all-non-fips")
        self.assertEqual(flags["macos-arm"], "--features ci-all-non-fips")
        self.assertEqual(flags["windows-arm-nonfips"], "")
        self.assertEqual(
            flags["windows-x86"],
            "--no-default-features --features protobuf",
        )

    def test_cache_keys_match_legacy(self) -> None:
        # Cache shared-keys must stay identical to the pre-consolidation values
        # in test-rust-core.yml so warm caches survive the refactor.
        keys = {r["name"]: r["cache_key"] for r in self.gha}
        self.assertEqual(keys["ubuntu-x64"], "core-test")
        self.assertEqual(keys["macos-arm"], "core-test")
        self.assertEqual(keys["windows-arm-nonfips"], "arm64-nonfips")
        self.assertEqual(keys["windows-x86"], "x86-core-test")

    def test_required_keys_on_every_row(self) -> None:
        required = {"name", "os", "trigger_level", "cargo_flags", "coverage", "cache_key"}
        for r in self.gha:
            missing = required - r.keys()
            self.assertFalse(missing, f"row {r['name']} missing keys {missing}")

    def test_ubuntu_x64_is_merge_queue_cell(self) -> None:
        # ubuntu-x64 is in both PR_CELLS and MERGE_QUEUE_CELLS (it's the fastest cell).
        # PR_CELLS wins for trigger_level ("pr"), but merge_queue_cell=True means
        # filter_active("merge_queue") returns only ubuntu-x64 at merge_group.
        mq = gm.filter_active(self.gha, "merge_queue")
        self.assertEqual(
            [r["name"] for r in mq], ["ubuntu-x64"],
            f"expected only ubuntu-x64 at merge_queue scope; got {[r['name'] for r in mq]}",
        )
        self.assertEqual(mq[0]["trigger_level"], "pr",
                         "ubuntu-x64 is in PR_CELLS — trigger_level must be 'pr'")
        self.assertTrue(mq[0].get("merge_queue_cell"),
                        "ubuntu-x64 is in MERGE_QUEUE_CELLS — merge_queue_cell must be True")


class SkipCellsTests(unittest.TestCase):
    """`--skip-cells`: rows left out of `--emit-active` by cell name."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(CORE_PATH, "core")

    def cli(self, *args: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, str(Path(__file__).parent / "generate_matrix.py"), *args],
            capture_output=True, text=True,
        )

    def outputs(self, event: str, skip: str) -> dict[str, str]:
        result = self.cli("--driver", "core", "--event", event, "--labels", "", "--emit-active", "--skip-cells", skip)
        self.assertEqual(result.returncode, 0, result.stderr)
        pairs = [line.split("=", 1) for line in result.stdout.splitlines()]
        self.assertEqual([k for k, _ in pairs], ["test_cells", "unskipped_rows", "matrix"], result.stdout)
        return dict(pairs)

    def emitted(self, event: str, skip: str) -> list[dict]:
        return json.loads(self.outputs(event, skip)["matrix"])

    def job_rows(self, level: str) -> list[dict]:
        return [r for r in gm.filter_active(self.gha, level) if r["os"] in ("ubuntu-latest", "macos-latest")]

    def test_core_cell_names_are_unique_at_every_level(self) -> None:
        for level in gm.TRIGGER_LEVELS:
            names = [gm.CELL_NAME["core"](r) for r in gm.filter_active(self.gha, level)]
            self.assertEqual(len(names), len(set(names)), level)
        self.assertIn("rust-core-ubuntu-x64-gcp", [gm.CELL_NAME["core"](r) for r in self.gha])

    def test_empty_value_emits_today_matrix(self) -> None:
        for event in ("pull_request", "merge_group", "push", "schedule"):
            with self.subTest(event=event):
                self.assertEqual(self.emitted(event, ""),
                                 gm.filter_active(self.gha, gm.level_for_event(event)))

    def test_named_cells_are_dropped_exactly(self) -> None:
        active = gm.filter_active(self.gha, "nightly")
        cases = {
            "rust-core-ubuntu-x64-aws": {("ubuntu-x64", "aws")},
            "rust-core-ubuntu-x64-gcp,rust-core-macos-arm-azure": {("ubuntu-x64", "gcp"), ("macos-arm", "azure")},
            # Unknown names, another driver's cell, a bare platform name and a prefix remove nothing.
            "no-such-cell,jdbc-java8-aws,ubuntu-x64,ubuntu-x64-aws,rust-core-ubuntu-x64,rust-core-ubuntu": set(),
        }
        for skip, dropped in cases.items():
            with self.subTest(skip=skip):
                rows = self.emitted("schedule", skip)
                self.assertEqual(rows, [r for r in active if (r["name"], r["cloud_provider"]) not in dropped])

    def test_every_test_cell_named_leaves_only_windows_rows(self) -> None:
        names = ",".join(gm.CELL_NAME["core"](r) for r in self.job_rows("pr"))
        rows = self.emitted("pull_request", names)
        self.assertEqual({r["name"] for r in rows}, {"windows-arm-nonfips", "windows-x86"})

    def test_test_cells_counts_test_rows_before_the_skip(self) -> None:
        for event, level in (("pull_request", "pr"), ("schedule", "nightly")):
            with self.subTest(event=event):
                rows = self.job_rows(level)
                self.assertGreater(len(rows), 0)
                self.assertEqual(self.outputs(event, "")["test_cells"], str(len(rows)))
                self.assertEqual(self.outputs(event, gm.CELL_NAME["core"](rows[0]))["test_cells"], str(len(rows)))

    def test_unskipped_rows_is_the_active_matrix_before_the_skip(self) -> None:
        for event, level in (("pull_request", "pr"), ("schedule", "nightly")):
            with self.subTest(event=event):
                active = gm.filter_active(self.gha, level)
                skip = gm.CELL_NAME["core"](self.job_rows(level)[0])
                outputs = self.outputs(event, skip)
                self.assertEqual(json.loads(outputs["unskipped_rows"]), active)
                self.assertEqual(len(json.loads(outputs["matrix"])), len(active) - 1)
        # Callers that split the output on "matrix=" must find only the matrix line.
        result = self.cli("--driver", "core", "--event", "pull_request", "--labels", "", "--emit-active")
        self.assertEqual(result.stdout.count("matrix="), 1, result.stdout)

    def test_windows_cells_are_errors(self) -> None:
        # At schedule scope each Windows platform has a row per cloud and its job
        # runs the first; leaving the first out would re-target the job, not skip it.
        windows_arm = [r["cloud_provider"] for r in gm.filter_active(self.gha, "nightly")
                       if r["name"] == "windows-arm-nonfips"]
        self.assertGreater(len(windows_arm), 1)
        self.assertEqual(windows_arm[0], "aws")
        for event, skip in (("schedule", "rust-core-windows-arm-nonfips-aws"),
                            ("pull_request", "rust-core-ubuntu-x64-aws,rust-core-windows-x86-gcp")):
            with self.subTest(event=event, skip=skip):
                result = self.cli("--driver", "core", "--event", event, "--emit-active", "--skip-cells", skip)
                self.assertEqual(result.returncode, 1, result.stdout)
                self.assertNotIn("matrix=", result.stdout)
                self.assertIn(skip.split(",")[-1], result.stderr)
                self.assertIn("cannot be skipped", result.stderr)

    def test_unsupported_uses_are_errors(self) -> None:
        for args in (("--driver", "python", "--event", "pull_request", "--emit-active", "--skip-cells", "x"),
                     ("--driver", "core", "--event", "pull_request", "--emit-build-targets", "--skip-cells", "x")):
            with self.subTest(args=args):
                result = self.cli(*args)
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn("--skip-cells", result.stderr)
        # An empty value is no use of the option, whatever the driver.
        result = self.cli("--driver", "python", "--event", "pull_request", "--emit-active", "--skip-cells", "")
        self.assertEqual(result.returncode, 0, result.stderr)


class CoreFipsMatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(CORE_FIPS_PATH, "core_fips")

    def test_pr_has_linux_and_windows_fips_hosts(self) -> None:
        names = {r["name"] for r in self.gha if r["trigger_level"] == "pr"}
        self.assertEqual(
            names,
            {
                "ubuntu-x64",
                "ubuntu-arm",
                "windows-x64",
            },
        )

    def test_macos_fips_is_nightly_only(self) -> None:
        macos = [r for r in self.gha if r["name"] in {"macos-x64", "macos-arm"}]
        self.assertEqual({r["name"] for r in macos}, {"macos-x64", "macos-arm"})
        for r in macos:
            self.assertEqual(
                r["trigger_level"],
                "nightly",
                f"{r['name']} should be nightly-only, got {r['trigger_level']}",
            )
        macos_hosts = {"macos-x64", "macos-arm"}
        for level in ("pr", "merge_queue", "merge"):
            active = {r["name"] for r in gm.filter_active(self.gha, level)}
            self.assertTrue(
                active.isdisjoint(macos_hosts),
                f"macOS FIPS must not run at {level}; got {sorted(active & macos_hosts)}",
            )

    def test_windows_fips_uses_x64_msvc_on_windows_2022(self) -> None:
        windows = next(r for r in self.gha if r["name"] == "windows-x64")
        self.assertEqual(windows["os"], "windows-2022")
        self.assertEqual(windows["msvc_arch"], "x64")
        self.assertNotIn("windows-arm", {r["name"] for r in self.gha})

    def test_cache_keys_are_unique_per_host(self) -> None:
        keys = [r["cache_key"] for r in self.gha]
        self.assertEqual(len(keys), len(set(keys)))

    def test_required_keys_on_every_row(self) -> None:
        required = {"name", "os", "platform", "arch", "trigger_level", "cache_key"}
        for row in self.gha:
            self.assertFalse(required - row.keys(), row["name"])

    def test_only_ubuntu_x64_runs_in_merge_queue(self) -> None:
        rows = gm.filter_active(self.gha, "merge_queue")
        self.assertEqual([r["name"] for r in rows], ["ubuntu-x64"])

    def test_all_hosts_run_at_nightly(self) -> None:
        expected = {
            "ubuntu-x64",
            "ubuntu-arm",
            "macos-x64",
            "macos-arm",
            "windows-x64",
        }
        self.assertEqual({r["name"] for r in self.gha}, expected)
        self.assertEqual(
            {r["name"] for r in gm.filter_active(self.gha, "nightly")},
            expected,
        )
        pr_and_merge = {"ubuntu-x64", "ubuntu-arm", "windows-x64"}
        for level in ("pr", "merge"):
            self.assertEqual(
                {r["name"] for r in gm.filter_active(self.gha, level)},
                pr_and_merge,
            )


class OdbcReferenceMatrixTests(unittest.TestCase):
    """_test-odbc-reference.yml lanes generated from models/odbc_reference.py."""

    ALL_LANES = {
        "Linux x64",
        "macOS Universal",
        "macOS Universal + iODBC",
        "Windows x64",
    }

    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(ODBC_REFERENCE_PATH, "odbc_reference")

    def test_lanes_and_runners(self) -> None:
        by_name = {r["name"]: r for r in self.gha}
        self.assertEqual(set(by_name), self.ALL_LANES)
        self.assertEqual(by_name["Linux x64"]["os"], "ubuntu-latest")
        self.assertEqual(by_name["macOS Universal"]["os"], "macos-latest")
        self.assertEqual(by_name["Windows x64"]["os"], "windows-latest")
        self.assertEqual(by_name["macOS Universal + iODBC"]["driver_manager"], "iodbc")
        self.assertEqual(by_name["macOS Universal"]["driver_manager"], "unixodbc")

    def test_every_cumulative_scope_runs_linux_and_windows(self) -> None:
        pr_and_merge = {"Linux x64", "Windows x64"}
        for level in ("pr", "merge"):
            self.assertEqual(
                {r["name"] for r in gm.filter_active(self.gha, level)},
                pr_and_merge,
                level,
            )
        self.assertEqual(
            {r["name"] for r in gm.filter_active(self.gha, "nightly")},
            self.ALL_LANES,
        )

    def test_merge_queue_runs_only_linux_x64(self) -> None:
        self.assertEqual(
            [r["name"] for r in gm.filter_active(self.gha, "merge_queue")],
            ["Linux x64"],
        )

    def test_required_keys_on_every_row(self) -> None:
        required = {"name", "os", "driver_lib", "driver_manager", "trigger_level"}
        for row in self.gha:
            self.assertFalse(required - row.keys(), row["name"])

    def test_no_json_rows(self) -> None:
        self.assertFalse([r for r in self.gha if r.get("result_format")])

    def test_validate_mappings_raises_on_missing_platform_row(self) -> None:
        original = gm.ODBC_REFERENCE_PLATFORM.pop(("windows", "x64"))
        try:
            with self.assertRaises(RuntimeError) as ctx:
                gm.generate(ODBC_REFERENCE_PATH, "odbc_reference")
            self.assertIn("ODBC_REFERENCE_PLATFORM", str(ctx.exception))
        finally:
            gm.ODBC_REFERENCE_PLATFORM[("windows", "x64")] = original


class MergeCellsSemanticsTests(unittest.TestCase):
    """MERGE_CELLS pin trigger_level=merge without running on PRs."""

    MODEL = (
        "PARAMS = {'OS': ['ubuntu', 'windows'], 'Arch': ['x64'], 'Cloud': ['aws']}\n"
        "CONSTRAINTS = []\n"
        "PR_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64', 'Cloud': 'aws'}]\n"
        "MERGE_CELLS = [{'OS': 'windows', 'Arch': 'x64', 'Cloud': 'aws'}]\n"
        "MERGE_QUEUE_CELLS = []\n"
        "JSON_CELLS = {}\n"
        "def merge_valid(_c):\n"
        "    return False\n"
        "MERGE_VALID = [merge_valid]\n"
    )

    def setUp(self) -> None:
        path = _write_model(self.MODEL)
        try:
            self.rows = gm.generate(path, "odbc")
        finally:
            path.unlink(missing_ok=True)

    def test_pr_excludes_merge_cells(self) -> None:
        names = sorted(r["name"] for r in gm.filter_active(self.rows, "pr"))
        self.assertEqual(names, ["ubuntu-x64-aws"])

    def test_merge_includes_pr_and_merge_cells(self) -> None:
        names = sorted(r["name"] for r in gm.filter_active(self.rows, "merge"))
        self.assertEqual(names, ["ubuntu-x64-aws", "windows-x64-aws"])

    def test_merge_queue_falls_back_to_pr(self) -> None:
        names = sorted(r["name"] for r in gm.filter_active(self.rows, "merge_queue"))
        self.assertEqual(names, ["ubuntu-x64-aws"])


class DotnetMatrixTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(DOTNET_PATH, "dotnet")

    def _keys(self, level: str, mode: str | None = None) -> list[tuple]:
        rows = gm.filter_active(self.gha, level)
        if mode:
            rows = [r for r in rows if r["mode"] == mode]
        return sorted(
            (r["mode"], r["os"], r["arch"], r.get("cloud_provider"), r["dotnet_version"])
            for r in rows
        )

    OSES = {"ubuntu-latest", "macos-latest", "windows-latest"}
    CLOUDS = {"aws", "azure", "gcp"}

    def test_pr_unit_matrix(self) -> None:
        self.assertEqual(
            self._keys("pr", "unit"),
            [
                ("unit", "ubuntu-latest", "x64", None, "net11.0"),
                ("unit", "windows-latest", "x64", None, "net481"),
                ("unit", "windows-latest", "x86", None, "net481"),
            ],
        )

    def test_pr_e2e_matrix(self) -> None:
        self.assertEqual(
            self._keys("pr", "e2e"),
            [
                ("e2e", "ubuntu-latest", "x64", "aws", "net11.0"),
                ("e2e", "windows-latest", "x64", "azure", "net481"),
                ("e2e", "windows-latest", "x86", "azure", "net481"),
            ],
        )

    def test_pr_old_driver_is_unix_net11(self) -> None:
        self.assertEqual(
            self._keys("pr", "e2e_old"),
            [("e2e_old", "ubuntu-latest", "x64", "aws", "net11.0")],
        )

    def test_merge_queue_skips_windows_x86(self) -> None:
        self.assertEqual(
            self._keys("merge_queue"),
            [
                ("e2e", "ubuntu-latest", "x64", "aws", "net11.0"),
                ("e2e", "windows-latest", "x64", "azure", "net481"),
                ("e2e_old", "ubuntu-latest", "x64", "aws", "net11.0"),
                ("unit", "ubuntu-latest", "x64", None, "net11.0"),
                ("unit", "windows-latest", "x64", None, "net481"),
            ],
        )
        self.assertFalse(
            [r for r in gm.filter_active(self.gha, "merge_queue") if r["arch"] == "x86"]
        )

    def test_merge_unit_is_os_by_kind(self) -> None:
        self.assertEqual(
            self._keys("merge", "unit"),
            [
                ("unit", "ubuntu-latest", "x64", None, "net11.0"),
                ("unit", "windows-latest", "x64", None, "net11.0"),
                ("unit", "windows-latest", "x64", None, "net481"),
                ("unit", "windows-latest", "x86", None, "net11.0"),
                ("unit", "windows-latest", "x86", None, "net481"),
            ],
        )

    def test_merge_e2e_is_os_by_cloud(self) -> None:
        rows = [
            r for r in gm.filter_active(self.gha, "merge")
            if r["mode"] == "e2e"
        ]
        pairs = {(r["os"], r["cloud_provider"]) for r in rows}
        want = {
            (os_, cloud)
            for os_ in ("ubuntu-latest", "windows-latest")
            for cloud in self.CLOUDS
        }
        self.assertEqual(pairs, want)
        unix_kinds = {
            "framework" if r["dotnet_version"] == "net481" else "modern"
            for r in rows
            if r["os"] != "windows-latest"
        }
        self.assertEqual(unix_kinds, {"modern"})
        win_kinds = {
            "framework" if r["dotnet_version"] == "net481" else "modern"
            for r in rows
            if r["os"] == "windows-latest"
        }
        self.assertEqual(win_kinds, {"framework", "modern"})

    def test_merge_keeps_old_driver(self) -> None:
        self.assertEqual(
            self._keys("merge", "e2e_old"),
            [("e2e_old", "ubuntu-latest", "x64", "aws", "net11.0")],
        )

    def test_nightly_unit_is_full_os_by_tfm(self) -> None:
        rows = [r for r in gm.filter_active(self.gha, "nightly") if r["mode"] == "unit"]
        got = sorted((r["os"], r["arch"], r["dotnet_version"]) for r in rows)
        want = sorted(
            [("ubuntu-latest", "x64", v) for v in ("net8.0", "net9.0", "net10.0", "net11.0")]
            + [("macos-latest", "arm", v) for v in ("net8.0", "net9.0", "net10.0", "net11.0")]
            + [
                ("windows-latest", arch, v)
                for arch in ("x64", "x86")
                for v in ("net8.0", "net9.0", "net10.0", "net11.0", "net481", "net472")
            ]
        )
        self.assertEqual(got, want)

    def test_net472_is_nightly_only(self) -> None:
        for level in ("pr", "merge"):
            rows = gm.filter_active(self.gha, level)
            self.assertFalse(
                [r for r in rows if r["dotnet_version"] == "net472"],
                level,
            )

    def test_nightly_e2e_matches_unit_os_tfm_and_spreads_clouds(self) -> None:
        unit = [r for r in gm.filter_active(self.gha, "nightly") if r["mode"] == "unit"]
        e2e = [r for r in gm.filter_active(self.gha, "nightly") if r["mode"] == "e2e"]
        self.assertEqual(
            sorted((r["os"], r["arch"], r["dotnet_version"]) for r in unit),
            sorted((r["os"], r["arch"], r["dotnet_version"]) for r in e2e),
        )
        for os_ in self.OSES:
            self.assertEqual(
                {r["cloud_provider"] for r in e2e if r["os"] == os_},
                self.CLOUDS,
                os_,
            )

    def test_unit_interop_tfm_mapping(self) -> None:
        by_tfm = {
            r["dotnet_version"]: r.get("interop_dotnet_version")
            for r in self.gha
            if r["mode"] == "unit"
        }
        self.assertEqual(by_tfm["net481"], "net481")
        self.assertEqual(by_tfm["net472"], "net472")
        self.assertEqual(by_tfm["net11.0"], "net11.0")
        self.assertEqual(by_tfm["net10.0"], "net10.0")
        self.assertEqual(by_tfm["net9.0"], "net9.0")
        net8 = [r for r in self.gha if r["mode"] == "unit" and r["dotnet_version"] == "net8.0"]
        self.assertTrue(net8)
        self.assertTrue(all("interop_dotnet_version" not in r for r in net8))

    def test_unit_rows_have_no_cloud(self) -> None:
        unit = [r for r in self.gha if r["mode"] == "unit"]
        self.assertTrue(unit)
        self.assertTrue(all("cloud_provider" not in r for r in unit))
        self.assertTrue(all(", aws," not in r["name"] and ", azure," not in r["name"] and ", gcp," not in r["name"] for r in unit))
        e2e = [r for r in self.gha if r["mode"] in ("e2e", "e2e_old")]
        self.assertTrue(e2e)
        self.assertTrue(all("cloud_provider" in r for r in e2e))

    def test_job_names_use_comma_separator(self) -> None:
        self.assertIn(
            "windows, x86, net481",
            {r["name"] for r in self.gha if r["mode"] == "unit"},
        )
        self.assertIn(
            "windows, x86, azure, net481, e2e",
            {r["name"] for r in self.gha if r["mode"] == "e2e"},
        )
        self.assertTrue(all(", " in r["name"] for r in self.gha))
        self.assertFalse(any("-x86-" in r["name"] or "-x64-" in r["name"] for r in self.gha))

    def test_windows_x86_builds_a_32_bit_process_over_a_32_bit_sf_core(self) -> None:
        x86 = [r for r in self.gha if r["arch"] == "x86"]
        self.assertTrue(x86)
        for r in x86:
            self.assertEqual(r["os"], "windows-latest", r["name"])
            self.assertEqual(r["sf_core_lib"], "sf_core.dll", r["name"])
            self.assertEqual(r["cargo_target"], "i686-pc-windows-msvc", r["name"])
            self.assertEqual(r["cargo_flags"], "--no-default-features --features protobuf", r["name"])
            self.assertEqual(r["dotnet_arch"], "x86", r["name"])
            self.assertEqual(r["dotnet_build_flags"], "-p:PlatformTarget=x86", r["name"])

    def test_other_cells_build_for_the_runner_architecture(self) -> None:
        for r in self.gha:
            if r["arch"] == "x86":
                continue
            for key in ("cargo_target", "dotnet_arch", "dotnet_build_flags"):
                self.assertNotIn(key, r, r["name"])

    def test_windows_x86_covers_every_tfm_at_nightly(self) -> None:
        nightly = gm.filter_active(self.gha, "nightly")
        for mode in ("unit", "e2e"):
            tfms = {r["dotnet_version"] for r in nightly if r["arch"] == "x86" and r["mode"] == mode}
            self.assertEqual(tfms, {"net472", "net481", "net8.0", "net9.0", "net10.0", "net11.0"}, mode)

    def test_net11_runs_on_linux_and_windows_at_pr_or_merge(self) -> None:
        rows = [r for r in gm.filter_active(self.gha, "merge") if r["dotnet_version"] == "net11.0"]
        self.assertEqual({r["os"] for r in rows}, {"ubuntu-latest", "windows-latest"})
        nightly = [r for r in gm.filter_active(self.gha, "nightly") if r["dotnet_version"] == "net11.0"]
        self.assertEqual({r["os"] for r in nightly}, self.OSES)


class JsonMergeQueueCellsTests(unittest.TestCase):
    """JSON_CELLS["merge_queue"] rows follow MERGE_QUEUE_CELLS semantics."""

    MODEL = (
        "PARAMS = {'OS': ['ubuntu', 'windows'], 'Arch': ['x64'], 'Cloud': ['aws', 'gcp'],\n"
        "          'DM': ['unixodbc']}\n"
        "CONSTRAINTS = []\n"
        "PR_CELLS = [{'OS': 'ubuntu', 'Arch': 'x64', 'Cloud': 'aws', 'DM': 'unixodbc'}]\n"
        "MERGE_QUEUE_CELLS = [{'OS': 'windows', 'Arch': 'x64', 'Cloud': 'aws', 'DM': 'unixodbc'}]\n"
        "JSON_CELLS = {'merge_queue': [\n"
        "    {'OS': 'ubuntu', 'Arch': 'x64', 'Cloud': 'aws', 'DM': 'unixodbc'},\n"
        "]}\n"
    )

    def setUp(self) -> None:
        path = _write_model(self.MODEL)
        try:
            self.rows = gm.generate(path, "odbc")
        finally:
            path.unlink(missing_ok=True)
        json_rows = [r for r in self.rows if r.get("result_format") == "json"]
        self.assertEqual(len(json_rows), 1)
        self.json_row = json_rows[0]

    def test_trigger_level_and_marker(self) -> None:
        self.assertEqual(self.json_row["trigger_level"], "merge_queue")
        self.assertTrue(self.json_row.get("merge_queue_cell"))

    def test_runs_at_merge_queue_alongside_mq_cells(self) -> None:
        names = sorted(r["name"] for r in gm.filter_active(self.rows, "merge_queue"))
        self.assertEqual(names, ["ubuntu-x64-aws-json", "windows-x64-aws"])

    def test_not_at_pr_but_at_push_and_nightly(self) -> None:
        self.assertNotIn(self.json_row, gm.filter_active(self.rows, "pr"))
        self.assertIn(self.json_row, gm.filter_active(self.rows, "merge"))
        self.assertIn(self.json_row, gm.filter_active(self.rows, "nightly"))


# ---------------------------------------------------------------------------
# Validation paths
# ---------------------------------------------------------------------------

class ValidationTests(unittest.TestCase):
    def test_pr_cell_violating_constraint_warns(self) -> None:
        path = _write_model(
            "PARAMS = {'OS': ['ubuntu', 'macos'], 'Arch': ['x64', 'arm'], 'Cloud': ['aws']}\n"
            "CONSTRAINTS = [lambda x: False if x['OS'] == 'macos' and x['Arch'] == 'x64' else True]\n"
            # macos+x64+aws violates the constraint above.
            "PR_CELLS = [{'OS': 'macos', 'Arch': 'x64', 'Cloud': 'aws'}]\n"
            "JSON_CELLS = {'pr': [], 'merge': [], 'nightly': []}\n"
        )
        # Use a tiny model that won't hit other validation paths.
        try:
            buf = io.StringIO()
            with redirect_stderr(buf):
                # We only want loader/constraint behavior; sidestep validate_mappings
                # by calling internals.
                params, constraints, _mv, pr_cells, _mq_cells, _json_cells = gm.load_model(path)
                all_combos = [
                    c for c in (
                        dict(zip(params.keys(), v))
                        for v in itertools.product(*params.values())
                    )
                    if gm.apply_constraints(c, constraints)
                ]
                valid_keys = {tuple(c.values()) for c in all_combos}
                for cell in pr_cells:
                    if tuple(cell.values()) not in valid_keys:
                        print(
                            f"WARNING: [pr] cell {cell} violates constraints",
                            file=sys.stderr,
                        )
            self.assertIn("violates constraints", buf.getvalue())
        finally:
            path.unlink(missing_ok=True)

    def test_validate_mappings_raises_on_missing_pair(self) -> None:
        # Force a (OS, Arch) the model allows but no mapping table contains.
        all_combos = [{"OS": "freebsd", "Arch": "x64", "Cloud": "aws"}]
        with self.assertRaises(RuntimeError) as ctx:
            gm.validate_mappings("odbc", all_combos)
        self.assertIn("freebsd", str(ctx.exception))

    def test_validate_mappings_raises_on_python_missing_platform(self) -> None:
        # macos-x64 is in GHA_RUNNER (so the first check passes) but if it
        # were missing from PYTHON_PLATFORM, py3.11+ rows would silently drop.
        # Simulate that drift by reaching past PYTHON_PLATFORM with a synthetic
        # combo on a runner that exists in GHA_RUNNER but a fictional arch
        # combination not in PYTHON_PLATFORM.
        original = gm.PYTHON_PLATFORM.pop(("macos", "x64"), None)
        try:
            all_combos = [{"OS": "macos", "Arch": "x64", "Cloud": "aws",
                           "PyVersion": "3.13", "HatchEnv": "test"}]
            with self.assertRaises(RuntimeError) as ctx:
                gm.validate_mappings("python", all_combos)
            self.assertIn("PYTHON_PLATFORM", str(ctx.exception))
            self.assertIn("macos", str(ctx.exception))
        finally:
            if original is not None:
                gm.PYTHON_PLATFORM[("macos", "x64")] = original


# ---------------------------------------------------------------------------
# JSON variants — cross-driver regression
# ---------------------------------------------------------------------------

class JsonVariantRegressionTests(unittest.TestCase):
    """
    Locks the JSON cell count at push-to-main scope across odbc + python.

    ODBC has 1 json cell (trigger_level="merge_queue", so it also runs at
    push-to-main and nightly).
    Python has 2 json cells, both at trigger_level="pr" — cumulative
    filtering means a "pr" row also appears at merge_queue, merge, and
    nightly scope, so no separate nightly entry is needed.
    Total at push-to-main scope: 3.
    """

    @classmethod
    def setUpClass(cls) -> None:
        cls.odbc_gha = gm.generate(ODBC_PATH, "odbc")
        cls.py_gha = gm.generate(PYTHON_PATH, "python")

    def test_combined_json_count_at_push_to_main(self) -> None:
        # push-to-main = filter_active("merge") = cumulative: pr + merge_queue + merge.
        push_scope = ("pr", "merge_queue", "merge")
        json_at_push = [
            r for r in (self.odbc_gha + self.py_gha)
            if r.get("result_format") == "json" and r["trigger_level"] in push_scope
        ]
        self.assertEqual(
            len(json_at_push), 3,
            f"expected 3 json cells active at push-to-main, got {len(json_at_push)}: "
            f"{[r['name'] for r in json_at_push]}",
        )

    def test_json_names_unchanged(self) -> None:
        json_names = sorted(
            r["name"] for r in (self.odbc_gha + self.py_gha)
            if r.get("result_format") == "json"
        )
        self.assertEqual(
            json_names,
            [
                "ubuntu-x64-aws-json",
                "ubuntu-x64-aws-py3.13-json",
                "ubuntu-x64-aws-py3.13-test-pandas-json",
            ],
        )


# ---------------------------------------------------------------------------
# Build targets — wheel-build alignment
# ---------------------------------------------------------------------------

# Helper: reverse-lookup cibw_key -> (OS, Arch) for build-target tests.
PYTHON_PLATFORM_BY_CIBW = {p["cibw_key"]: pair for pair, p in gm.PYTHON_PLATFORM.items()}


class BuildTargetsTests(unittest.TestCase):
    """
    Coverage for the --emit-build-targets generator mode that drives
    _build-python-wheels.yml's `targets:` input.

    Locks in three invariants:
      * Coverage equivalence — every active test row with a wheel_artifact
        has a corresponding (cibw_key, py) entry in build_targets.
      * No over-build — every (cibw_key, py) in build_targets traces back
        to at least one active test row at the same trigger level.
      * Per-trigger contraction — PR build targets are a subset of merge,
        which is a subset of nightly. PR builds at most as many wheels as
        tests need.
    """

    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(PYTHON_PATH, "python")
        cls.targets_pr         = gm.build_targets("python", "pull_request")
        cls.targets_merge_group = gm.build_targets("python", "merge_group")  # MQ only
        cls.targets_push       = gm.build_targets("python", "push")           # full push-to-main
        cls.targets_nightly    = gm.build_targets("python", "schedule")

    def _active_wheel_rows(self, level: str) -> list:
        return [
            r for r in gm.filter_active(self.gha, level)
            if r.get("wheel_artifact")
        ]

    def _expected_targets(self, level: str) -> dict[str, set[str]]:
        artifact_to_pair = {p["wheel_artifact"]: pair for pair, p in gm.PYTHON_PLATFORM.items()}
        out: dict[str, set[str]] = {}
        for r in self._active_wheel_rows(level):
            pair = artifact_to_pair[r["wheel_artifact"]]
            out.setdefault(gm.PYTHON_PLATFORM[pair]["cibw_key"], set()).add(r["py"])
        return out

    def test_only_python_driver_supported(self) -> None:
        with self.assertRaises(ValueError) as ctx:
            gm.build_targets("odbc", "pull_request")
        self.assertIn("python", str(ctx.exception))

    def test_pr_targets_match_active_wheel_rows(self) -> None:
        expected = self._expected_targets("pr")
        actual = {k: set(v) for k, v in self.targets_pr.items()}
        self.assertEqual(actual, expected)

    def test_merge_group_targets_match_active_wheel_rows(self) -> None:
        # merge_group (merge_queue level) is non-cumulative: only MQ cells' wheels.
        expected = self._expected_targets("merge_queue")
        actual = {k: set(v) for k, v in self.targets_merge_group.items()}
        self.assertEqual(actual, expected)

    def test_push_targets_match_active_wheel_rows(self) -> None:
        # push-to-main (merge level) is cumulative: pr + merge_queue + merge.
        expected = self._expected_targets("merge")
        actual = {k: set(v) for k, v in self.targets_push.items()}
        self.assertEqual(actual, expected)

    def test_nightly_targets_match_active_wheel_rows(self) -> None:
        expected = self._expected_targets("nightly")
        actual = {k: set(v) for k, v in self.targets_nightly.items()}
        self.assertEqual(actual, expected)

    def test_pr_subset_of_push_subset_of_nightly(self) -> None:
        # Contraction: PR ⊆ push-to-main ⊆ nightly.
        # (merge_group is non-cumulative so PR ⊄ merge_group is expected.)
        for cibw_key, versions in self.targets_pr.items():
            self.assertIn(
                cibw_key, self.targets_push,
                f"PR builds {cibw_key} but push-to-main does not — every PR cell "
                f"must also be active at push-to-main (cumulative trigger filter).",
            )
            self.assertTrue(
                set(versions).issubset(self.targets_push[cibw_key]),
                f"PR-level {cibw_key} versions {versions} not a subset of push {self.targets_push[cibw_key]}",
            )
        for cibw_key, versions in self.targets_push.items():
            self.assertIn(
                cibw_key, self.targets_nightly,
                f"push builds {cibw_key} but nightly does not — full cartesian "
                f"product should always cover push-to-main cells.",
            )
            self.assertTrue(
                set(versions).issubset(self.targets_nightly[cibw_key]),
                f"push-level {cibw_key} versions {versions} not a subset of nightly {self.targets_nightly[cibw_key]}",
            )

    def test_no_overbuild(self) -> None:
        # Every (cibw_key, py) in build_targets must correspond to >=1 active
        # test row at the same level. Catches "we build wheels nothing tests".
        artifact_to_pair = {p["wheel_artifact"]: pair for pair, p in gm.PYTHON_PLATFORM.items()}
        for level, targets in [
            ("pr",          self.targets_pr),
            ("merge_queue", self.targets_merge_group),
            ("merge",       self.targets_push),
            ("nightly",     self.targets_nightly),
        ]:
            active = self._active_wheel_rows(level)
            for cibw_key, versions in targets.items():
                target_pair = PYTHON_PLATFORM_BY_CIBW[cibw_key]
                for v in versions:
                    matches = [
                        r for r in active
                        if artifact_to_pair[r["wheel_artifact"]] == target_pair
                        and r["py"] == v
                    ]
                    self.assertTrue(
                        matches,
                        f"[{level}] {cibw_key}/py{v} in build_targets but no test row consumes it",
                    )

    def test_no_underbuild(self) -> None:
        # Every active test row with a wheel_artifact has a (cibw_key, py)
        # entry in build_targets. Catches "test row references a wheel that
        # won't be built", which would 404 actions/download-artifact at runtime.
        artifact_to_pair = {p["wheel_artifact"]: pair for pair, p in gm.PYTHON_PLATFORM.items()}
        for level, targets in [
            ("pr",          self.targets_pr),
            ("merge_queue", self.targets_merge_group),
            ("merge",       self.targets_push),
            ("nightly",     self.targets_nightly),
        ]:
            for r in self._active_wheel_rows(level):
                pair = artifact_to_pair[r["wheel_artifact"]]
                cibw_key = gm.PYTHON_PLATFORM[pair]["cibw_key"]
                self.assertIn(
                    cibw_key, targets,
                    f"[{level}] test row {r['name']} needs wheel for {cibw_key} "
                    f"but build_targets has no entry for that platform",
                )
                self.assertIn(
                    r["py"], targets[cibw_key],
                    f"[{level}] test row {r['name']} needs py{r['py']} on {cibw_key} "
                    f"but build_targets[{cibw_key}] = {targets[cibw_key]}",
                )

    def test_sdist_py_excluded_from_targets(self) -> None:
        # Sdist-only versions have no wheel_artifact and must NOT appear in
        # build_targets at any level.
        for level, targets in [
            ("pr",          self.targets_pr),
            ("merge_queue", self.targets_merge_group),
            ("merge",       self.targets_push),
            ("nightly",     self.targets_nightly),
        ]:
            for cibw_key, versions in targets.items():
                for py in gm.SDIST_PY:
                    self.assertNotIn(
                        py, versions,
                        f"[{level}] py{py} listed under {cibw_key} in build_targets, "
                        f"but it is sdist-only (SDIST_PY) and shouldn't be wheel-built",
                    )

    def test_nightly_targets_match_legacy_hardcoded_json(self) -> None:
        # Regression guard: pins nightly build_targets so a future PR can't
        # silently shrink wheel coverage without a corresponding model edit.
        # Updated after cloud rotation was moved into CONSTRAINTS (models/python.py):
        # each PyVersion maps to exactly one cloud, so all versions now appear at
        # nightly for every platform (each runs once against its assigned cloud).
        # Windows-arm excludes 3.13, 3.14, 3.14t, 3.15, and 3.15t (no win-arm wheel for those).
        legacy = {
            "linux_x86":   {"3.11", "3.12", "3.13", "3.14", "3.14t", "3.15", "3.15t"},
            "linux_aarch": {"3.11", "3.12", "3.13", "3.14", "3.14t", "3.15", "3.15t"},
            "macos_arm":   {"3.11", "3.12", "3.13", "3.14", "3.14t", "3.15", "3.15t"},
            "macos_x86":   {"3.11", "3.12", "3.13", "3.14", "3.14t", "3.15", "3.15t"},
            "windows_x86": {"3.11", "3.12", "3.13", "3.14", "3.14t", "3.15", "3.15t"},
            "windows_arm": {"3.11", "3.12"},
        }
        actual = {k: set(v) for k, v in self.targets_nightly.items()}
        self.assertEqual(
            actual, legacy,
            "nightly build_targets diverged from the legacy test-python.yml "
            "hardcoded targets JSON. If this is intentional (e.g. a PARAMS edit), "
            "update the `legacy` dict in this test to match.",
        )

    def test_emit_build_targets_cli_format(self) -> None:
        # CLI emits exactly one line of the form `targets=<json>`.
        import contextlib
        import io
        import json as _json
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            gm.emit_build_targets("python", "pull_request")
        line = buf.getvalue().rstrip("\n")
        self.assertTrue(line.startswith("targets="))
        payload = _json.loads(line[len("targets="):])
        self.assertEqual(payload, self.targets_pr)

    def test_python_platform_has_cibw_key(self) -> None:
        # Every PYTHON_PLATFORM row must declare cibw_key. validate_mappings
        # enforces this at generate() time; this test pins it independently.
        for pair, meta in gm.PYTHON_PLATFORM.items():
            self.assertIn(
                "cibw_key", meta,
                f"PYTHON_PLATFORM[{pair}] missing 'cibw_key' — "
                f"--emit-build-targets cannot translate this platform.",
            )

    def test_validate_mappings_raises_on_missing_cibw_key(self) -> None:
        # Drift simulation: pop cibw_key from one row, validate_mappings
        # must fail loud rather than silently degrade.
        original = gm.PYTHON_PLATFORM[("ubuntu", "x64")].copy()
        gm.PYTHON_PLATFORM[("ubuntu", "x64")].pop("cibw_key")
        try:
            with self.assertRaises(RuntimeError) as ctx:
                gm.generate(PYTHON_PATH, "python")
            self.assertIn("cibw_key", str(ctx.exception))
        finally:
            gm.PYTHON_PLATFORM[("ubuntu", "x64")] = original


# ---------------------------------------------------------------------------
# Build matrix — ODBC driver-build alignment
# ---------------------------------------------------------------------------

class OdbcBuildMatrixTests(unittest.TestCase):
    """
    Coverage for the --emit-build-matrix generator mode that drives
    test-odbc.yml's build_odbc_driver matrix.

    Locks in:
      * Coverage equivalence — every active test row with driver_artifact
        has a corresponding build matrix entry.
      * No over-build / under-build — the build matrix is a deduplicated
        projection of active test rows' driver_artifact.
      * Per-trigger contraction — PR ⊆ push-to-main ⊆ nightly.
        (merge_group is non-cumulative; PR ⊄ merge_group is expected.)
      * Legacy parity — at nightly the matrix matches the previously
        hardcoded include block in test-odbc.yml.
      * Schema — required fields are present, optional fields appear only
        where applicable, output is alphabetically ordered.
    """

    @classmethod
    def setUpClass(cls) -> None:
        cls.gha = gm.generate(ODBC_PATH, "odbc")
        cls.matrix_pr          = gm.build_matrix("odbc", "pull_request")
        cls.matrix_merge_group = gm.build_matrix("odbc", "merge_group")  # MQ only
        cls.matrix_push        = gm.build_matrix("odbc", "push")          # full push-to-main
        cls.matrix_nightly     = gm.build_matrix("odbc", "schedule")

    def _active_artifact_rows(self, level: str) -> list:
        return [
            r for r in gm.filter_active(self.gha, level)
            if r.get("driver_artifact")
        ]

    def test_only_odbc_driver_supported(self) -> None:
        with self.assertRaises(ValueError) as ctx:
            gm.build_matrix("python", "pull_request")
        self.assertIn("odbc", str(ctx.exception))
        with self.assertRaises(ValueError) as ctx:
            gm.build_matrix("core", "pull_request")
        self.assertIn("odbc", str(ctx.exception))

    def test_pr_matches_active_rows(self) -> None:
        expected_names = {r["driver_artifact"] for r in self._active_artifact_rows("pr")}
        actual_names = {entry["name"] for entry in self.matrix_pr}
        self.assertEqual(actual_names, expected_names)

    def test_merge_group_matches_active_rows(self) -> None:
        # merge_group (merge_queue level) is non-cumulative: only MQ cells' artifacts.
        expected_names = {r["driver_artifact"] for r in self._active_artifact_rows("merge_queue")}
        actual_names = {entry["name"] for entry in self.matrix_merge_group}
        self.assertEqual(actual_names, expected_names)

    def test_push_matches_active_rows(self) -> None:
        # push-to-main (merge level) is cumulative: pr + merge_queue + merge.
        expected_names = {r["driver_artifact"] for r in self._active_artifact_rows("merge")}
        actual_names = {entry["name"] for entry in self.matrix_push}
        self.assertEqual(actual_names, expected_names)

    def test_nightly_matches_active_rows(self) -> None:
        expected_names = {r["driver_artifact"] for r in self._active_artifact_rows("nightly")}
        actual_names = {entry["name"] for entry in self.matrix_nightly}
        self.assertEqual(actual_names, expected_names)

    def test_pr_subset_of_push_subset_of_nightly(self) -> None:
        # PR ⊆ push-to-main ⊆ nightly (cumulative contraction).
        # merge_group is non-cumulative; PR ⊄ merge_group is expected behaviour.
        names_pr      = {e["name"] for e in self.matrix_pr}
        names_push    = {e["name"] for e in self.matrix_push}
        names_nightly = {e["name"] for e in self.matrix_nightly}
        self.assertTrue(names_pr.issubset(names_push),
                        f"PR names {names_pr} not subset of push-to-main {names_push}")
        self.assertTrue(names_push.issubset(names_nightly),
                        f"push names {names_push} not subset of nightly {names_nightly}")

    def test_no_duplicates_per_level(self) -> None:
        for level, matrix in [
            ("pr",          self.matrix_pr),
            ("merge_group", self.matrix_merge_group),
            ("push",        self.matrix_push),
            ("nightly",     self.matrix_nightly),
        ]:
            names = [e["name"] for e in matrix]
            self.assertEqual(
                len(names), len(set(names)),
                f"[{level}] build_matrix has duplicate entries: {names}",
            )

    def test_nightly_matches_legacy_hardcoded_matrix(self) -> None:
        # Regression guard: at nightly scope the generator output must be the
        # set previously hardcoded as build_odbc_driver:matrix:include in
        # test-odbc.yml. If a future PR shrinks ODBC_PLATFORM, this test
        # signals the change so the workflow assumption (nightly builds all 5
        # driver flavours) can be updated deliberately.
        legacy = {
            "Linux x64":     {"os": "ubuntu-latest", "driver_lib": "libsfodbc.so",
                              "cache_key": "odbc"},
            "macOS ARM64":   {"os": "macos-latest", "driver_lib": "libsfodbc.dylib",
                              "cache_key": "odbc"},
            "Windows x64":   {"os": "windows-latest", "driver_lib": "sfodbc.dll",
                              "cache_key": "odbc-x64",
                              "vcpkg_triplet": "x64-windows"},
            "Windows x86":   {"os": "windows-latest", "driver_lib": "sfodbc32.dll",
                              "cargo_target": "i686-pc-windows-msvc",
                              "cargo_extra": "--no-default-features",
                              "cache_key": "odbc-x86",
                              "msvc_arch": "x86", "vcpkg_triplet": "x86-windows"},
            "Windows ARM64": {"os": "windows-11-arm", "driver_lib": "sfodbc.dll",
                              "cache_key": "odbc-arm64",
                              "msvc_arch": "arm64", "vcpkg_triplet": "arm64-windows"},
        }
        actual = {e["name"]: {k: v for k, v in e.items() if k not in ("name", "driver_artifact")}
                  for e in self.matrix_nightly}
        self.assertEqual(
            actual, legacy,
            "nightly build_matrix diverged from the legacy test-odbc.yml "
            "hardcoded build_odbc_driver matrix. If this is intentional, "
            "update the `legacy` dict in this test to match.",
        )

    def test_required_keys_on_every_entry(self) -> None:
        required = {"name", "os", "driver_lib", "driver_artifact", "cache_key"}
        for level, matrix in [
            ("pr",          self.matrix_pr),
            ("merge_group", self.matrix_merge_group),
            ("push",        self.matrix_push),
            ("nightly",     self.matrix_nightly),
        ]:
            for entry in matrix:
                missing = required - entry.keys()
                self.assertFalse(
                    missing,
                    f"[{level}] build_matrix entry {entry['name']} missing keys {missing}",
                )

    def test_optional_keys_only_where_applicable(self) -> None:
        # cargo_target only on Windows x86; msvc_arch only on Windows non-x64;
        # vcpkg_triplet only on Windows; cargo_extra only on Windows.
        for entry in self.matrix_nightly:
            name = entry["name"]
            if name == "Windows x86":
                self.assertEqual(entry.get("cargo_target"), "i686-pc-windows-msvc")
            elif name in ("Windows x64", "Windows ARM64"):
                self.assertNotIn("cargo_target", entry, name)
            else:  # Linux / macOS lanes
                self.assertNotIn("cargo_target", entry, name)
                self.assertNotIn("cargo_extra", entry, name)
                self.assertNotIn("msvc_arch", entry, name)
                self.assertNotIn("vcpkg_triplet", entry, name)

    def test_pr_count_at_3(self) -> None:
        # Pin the post-MERGE_VALID PR-level count: 3 driver flavours
        # (Linux x64, Windows x64, Windows x86). macOS ARM64 is nightly-only.
        # Windows ARM64 is only at merge_queue level via MERGE_QUEUE_CELLS.
        self.assertEqual(
            len(self.matrix_pr), 3,
            f"expected 3 PR-level driver builds; got {len(self.matrix_pr)}: "
            f"{[e['name'] for e in self.matrix_pr]}",
        )
        self.assertEqual(
            {e["name"] for e in self.matrix_pr},
            {"Linux x64", "Windows x64", "Windows x86"},
        )

    def test_merge_group_includes_linux_x64(self) -> None:
        # Linux x64 is the MERGE_QUEUE_CELLS cell (ubuntu-x64-gcp),
        # so the merge_group build matrix must include it.
        names = {e["name"] for e in self.matrix_merge_group}
        self.assertIn("Linux x64", names)

    def test_emit_build_matrix_cli_format(self) -> None:
        # CLI emits exactly one line of the form `matrix=<json>`.
        import contextlib
        import io
        import json as _json
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            gm.emit_build_matrix("odbc", "pull_request")
        line = buf.getvalue().rstrip("\n")
        self.assertTrue(line.startswith("matrix="))
        payload = _json.loads(line[len("matrix="):])
        self.assertEqual(payload, self.matrix_pr)

    def test_validate_mappings_raises_on_missing_cache_key(self) -> None:
        # Drift simulation: pop cache_key from a built lane, generate() must
        # fail loud rather than silently emit a build entry without a cache
        # key.
        original = gm.ODBC_PLATFORM[("ubuntu", "x64")].copy()
        gm.ODBC_PLATFORM[("ubuntu", "x64")].pop("cache_key")
        try:
            with self.assertRaises(RuntimeError) as ctx:
                gm.generate(ODBC_PATH, "odbc")
            self.assertIn("cache_key", str(ctx.exception))
        finally:
            gm.ODBC_PLATFORM[("ubuntu", "x64")] = original

    def test_alphabetical_order(self) -> None:
        # Reproducibility: output is sorted by name regardless of which test
        # row triggered the lane's inclusion first.
        for level, matrix in [
            ("pr",          self.matrix_pr),
            ("merge_group", self.matrix_merge_group),
            ("push",        self.matrix_push),
            ("nightly",     self.matrix_nightly),
        ]:
            names = [e["name"] for e in matrix]
            self.assertEqual(
                names, sorted(names),
                f"[{level}] build_matrix entries not in alphabetical order: {names}",
            )


# ---------------------------------------------------------------------------
# Trigger-level filtering
# ---------------------------------------------------------------------------

class FilterTests(unittest.TestCase):
    def test_level_for_event(self) -> None:
        self.assertEqual(gm.level_for_event("pull_request"), "pr")
        self.assertEqual(gm.level_for_event("push"), "merge")           # push to main: full pairwise set
        self.assertEqual(gm.level_for_event("merge_group"), "merge_queue")  # merge queue: MQ cells only
        self.assertEqual(gm.level_for_event("schedule"), "nightly")
        self.assertEqual(gm.level_for_event("unknown"), "pr")
        self.assertEqual(gm.level_for_event(None), "pr")

    def test_filter_active_cumulative(self) -> None:
        rows = [
            {"trigger_level": "pr"},
            {"trigger_level": "merge_queue", "merge_queue_cell": True},
            {"trigger_level": "merge"},
            {"trigger_level": "nightly"},
        ]
        # pr: only pr rows (cumulative cap = 0)
        self.assertEqual(len(gm.filter_active(rows, "pr")), 1)
        # merge: cumulative — pr + merge_queue + merge (3 rows)
        self.assertEqual(len(gm.filter_active(rows, "merge")), 3)
        # nightly: all 4 rows
        self.assertEqual(len(gm.filter_active(rows, "nightly")), 4)

    def test_filter_active_merge_queue_non_cumulative(self) -> None:
        """merge_queue level returns rows with merge_queue_cell=True (not all pr rows)."""
        rows = [
            {"trigger_level": "pr"},
            {"trigger_level": "merge_queue", "merge_queue_cell": True},
            {"trigger_level": "merge"},
            {"trigger_level": "nightly"},
        ]
        mq = gm.filter_active(rows, "merge_queue")
        self.assertEqual(len(mq), 1)
        self.assertEqual(mq[0]["trigger_level"], "merge_queue")

    def test_filter_active_merge_queue_includes_pr_cell_with_marker(self) -> None:
        """A 'pr' row with merge_queue_cell=True must be returned at merge_queue level.

        This is the case when a cell is in both PR_CELLS and MERGE_QUEUE_CELLS:
        PR_CELLS wins for trigger_level assignment, but the row is still selected
        at merge_queue because merge_queue_cell=True is set.
        """
        rows = [
            {"trigger_level": "pr", "name": "other-pr"},           # NOT in MQ
            {"trigger_level": "pr", "name": "shared", "merge_queue_cell": True},  # in both
            {"trigger_level": "merge", "name": "pairwise"},
        ]
        mq = gm.filter_active(rows, "merge_queue")
        self.assertEqual(len(mq), 1)
        self.assertEqual(mq[0]["name"], "shared")
        # pr filter still includes BOTH pr rows (cumulative, trigger_level-based)
        pr = gm.filter_active(rows, "pr")
        self.assertEqual(len(pr), 2)

    def test_filter_active_merge_queue_fallback_to_pr(self) -> None:
        """When no merge_queue rows exist, filter returns PR_CELLS as fallback."""
        rows = [
            {"trigger_level": "pr"},
            {"trigger_level": "merge"},
            {"trigger_level": "nightly"},
        ]
        mq = gm.filter_active(rows, "merge_queue")
        self.assertEqual(len(mq), 1)
        self.assertEqual(mq[0]["trigger_level"], "pr")

    def test_filter_active_merge_queue_is_subset_of_merge(self) -> None:
        """Every merge_queue row must also be included in the cumulative merge set."""
        rows = [
            {"trigger_level": "pr",          "name": "a"},
            {"trigger_level": "merge_queue", "name": "b"},
            {"trigger_level": "merge",       "name": "c"},
            {"trigger_level": "nightly",     "name": "d"},
        ]
        mq_names  = {r["name"] for r in gm.filter_active(rows, "merge_queue")}
        all_merge = {r["name"] for r in gm.filter_active(rows, "merge")}
        self.assertTrue(mq_names.issubset(all_merge))


class LabelResolutionTests(unittest.TestCase):
    """
    Lock in the scope-up label semantics: PR labels can upgrade the trigger
    level above what the event would produce, but never downgrade it. Multiple
    scope-up labels: highest wins. Unknown labels are ignored.
    """

    def test_empty_labels_falls_back_to_event(self) -> None:
        self.assertEqual(gm.level_for_event_and_labels("pull_request", []), "pr")
        self.assertEqual(gm.level_for_event_and_labels("pull_request", None), "pr")
        self.assertEqual(gm.level_for_event_and_labels("merge_group", []), "merge_queue")

    def test_scope_merge_queue_label_upgrades_pr_to_merge_queue(self) -> None:
        # ci:scope-merge-queue on a PR reproduces exactly what merge_group runs.
        self.assertEqual(
            gm.level_for_event_and_labels("pull_request", ["ci:scope-merge-queue"]),
            "merge_queue",
        )

    def test_scope_merge_label_upgrades_pr_to_merge(self) -> None:
        self.assertEqual(
            gm.level_for_event_and_labels("pull_request", ["ci:scope-merge"]),
            "merge",
        )

    def test_scope_merge_label_upgrades_merge_queue_to_merge(self) -> None:
        # ci:scope-merge on a merge_group event upgrades merge_queue → merge.
        self.assertEqual(
            gm.level_for_event_and_labels("merge_group", ["ci:scope-merge"]),
            "merge",
        )

    def test_scope_nightly_label_upgrades_pr_to_nightly(self) -> None:
        self.assertEqual(
            gm.level_for_event_and_labels("pull_request", ["ci:scope-nightly"]),
            "nightly",
        )

    def test_multiple_scope_labels_highest_wins(self) -> None:
        self.assertEqual(
            gm.level_for_event_and_labels(
                "pull_request", ["ci:scope-merge", "ci:scope-nightly"]
            ),
            "nightly",
        )

    def test_unknown_labels_ignored(self) -> None:
        self.assertEqual(
            gm.level_for_event_and_labels("pull_request", ["bug", "enhancement"]),
            "pr",
        )

    def test_label_cannot_downgrade_event(self) -> None:
        # ci:scope-merge on a merge_group event upgrades to merge (not downgraded to pr).
        self.assertEqual(
            gm.level_for_event_and_labels("merge_group", ["ci:scope-merge"]),
            "merge",
        )
        # And cannot pull schedule (nightly) down to merge.
        self.assertEqual(
            gm.level_for_event_and_labels("schedule", ["ci:scope-merge"]),
            "nightly",
        )


if __name__ == "__main__":
    unittest.main()
