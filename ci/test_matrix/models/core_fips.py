"""Rust core FIPS smoke-test coverage model."""

PARAMS = {
    "OS": ["ubuntu", "macos", "windows"],
    "Arch": ["x64", "arm"],
}


def is_valid(c):
    """Block-list: return False to forbid a combo, fall through to allow."""
    if c["OS"] == "windows":
        if c["Arch"] == "arm":
            return False
    return True


CONSTRAINTS = [is_valid]


def merge_valid(c):
    """Pairwise-only block-list: combos returning False run at nightly only.

    macOS FIPS smoke and artifacts share this matrix. Both macOS hosts are
    off the pairwise merge cover and are not PR cells, so they run only in
    the nightly cartesian product. Linux and Windows PR cells are unchanged.
    """
    if c["OS"] == "macos":
        return False
    return True


MERGE_VALID = [merge_valid]

PR_CELLS = [
    {"OS": "ubuntu", "Arch": "x64"},
    {"OS": "ubuntu", "Arch": "arm"},
    {"OS": "windows", "Arch": "x64"},
]

MERGE_QUEUE_CELLS = [
    {"OS": "ubuntu", "Arch": "x64"},
]

JSON_CELLS = {"pr": [], "merge": [], "nightly": []}
