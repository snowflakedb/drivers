#!/usr/bin/env python3
"""Snowflake Universal Driver migration helper. Python 3.8+ standard library only.

Subcommands (run with -h for options):
  env     PROJECT   detect the build/test environment; with --use/--test/... record the confirmed one
  all     PROJECT   detect + fetch + deps + scan; prints BRIEF.md
  detect  PROJECT   which Snowflake driver/version the project uses and where it is pinned
  fetch             download the behavior-difference (BD) catalog, changelog and migration guides
  deps    PROJECT   registry diff old vs new package: dropped/added deps, runtime, ecosystem pins
  scan    PROJECT   grep the code for identifiers named in the BDs + list review hotspots
  show    ID...     print full BD entries by id (e.g. types/foo-bar or BD#12)
  index   [--all]   reprint BRIEF.md, or the full one-line index of every real difference
  baseline PROJECT  run the env steps on the UNMODIFIED project in a clean copy (old driver)
  verify  PROJECT   run the same steps on the current project in a fresh copy; diff tests/outputs vs the baseline
  symbols NAME...   find classes/functions/options by name in the installed new (or --old) driver package
  read    FILE...   print files or line ranges (FILE:A-B); relative paths fall back to the work dir
  grep    PATTERN   search the work dir digests (or given files/dirs) for a regex
  doc     URL       fetch a docs.snowflake.com page as compact text

Everything is written to a work directory OUTSIDE the project: `env` (or `all`, if `env` was not run) creates
a fresh unique one with mkdtemp (<tmp>/ud-migration-<name>-XXXX) and later commands find it again through a
pointer in a per-user state dir; override with --out. No command needs a shell.
"""
import argparse
import concurrent.futures
import functools
import hashlib
import html.parser
import json
import os
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path

REPO = "snowflakedb/drivers"
API = "https://api.github.com/repos/" + REPO
RAW = "https://raw.githubusercontent.com/" + REPO + "/{ref}/{path}"
BLOB = "https://github.com/" + REPO + "/blob/{ref}/{path}"
DOCS = "https://docs.snowflake.com/en/"

DRIVERS = {
    "python": {
        "title": "Python - snowflake-connector-python",
        "registry": "pypi", "package": "snowflake-connector-python", "new_major": 5,
        "bd": "python/behavior_differences", "tag": "snowflake-connector-python/",
        "changelog": "python/CHANGELOG.md",
        "guides": [DOCS + "developer-guide/python-connector/python-connector-upgrade",
                   DOCS + "release-notes/clients-drivers/python-connector-{year}"],
        "old_changelog": "https://raw.githubusercontent.com/snowflakedb/snowflake-connector-python/main/DESCRIPTION.md",
        "new_pkg": "PyPI snowflake-connector-python >=5 (same package and import name)",
    },
    "jdbc": {
        "title": "JDBC - net.snowflake:snowflake-jdbc",
        "registry": "maven", "package": "net.snowflake:snowflake-jdbc-native", "new_major": 5,
        "bd": "jdbc/behavior_differences", "tag": "snowflake-jdbc/",
        "changelog": "jdbc/CHANGELOG.md",
        "guides": [DOCS + "developer-guide/jdbc/jdbc-migrate-5x",
                   DOCS + "release-notes/clients-drivers/jdbc-{year}"],
        "guides_old_major_3": [DOCS + "developer-guide/jdbc/jdbc-migration"],
        "old_changelog": "https://raw.githubusercontent.com/snowflakedb/snowflake-jdbc/master/CHANGELOG.md",
        "new_pkg": "Maven net.snowflake:snowflake-jdbc-native:<ver>:<os-classifier> (NEW artifactId; "
                   "or snowflake-jdbc-native-all:<ver> without classifier). Remove the old artifact.",
    },
    "nodejs": {
        "title": "Node.js - snowflake-sdk",
        "registry": "npm", "package": "snowflake-sdk", "new_major": 4,
        "bd": "nodejs/BehaviorDifferences.yaml", "tag": "snowflake-connector-nodejs/",
        "changelog": "nodejs/CHANGELOG.md",
        "guides": [DOCS + "release-notes/clients-drivers/nodejs-{year}"],
        "old_changelog": "https://raw.githubusercontent.com/snowflakedb/snowflake-connector-nodejs/master/CHANGELOG.md",
        "new_pkg": "npm snowflake-sdk >=4 (same name; may be a prerelease on the 'beta' dist-tag: pin it exactly, "
                   "a ^4 range does not match prereleases)",
    },
    "odbc": {
        "title": "ODBC - Snowflake ODBC driver",
        "registry": "sfc-repo", "package": "odbc", "new_major": 4,
        "bd": "odbc_tests/behavior_differences", "tag": "snowflake-odbc/",
        "changelog": "odbc/CHANGELOG.md",
        "guides": [DOCS + "developer-guide/odbc/odbc-migration",
                   DOCS + "release-notes/clients-drivers/odbc-{year}"],
        "old_changelog": None,
        "new_pkg": "https://sfc-repo.snowflakecomputing.com/odbc/<platform>/<ver>/ (tar.gz/rpm/deb/msi/pkg). "
                   "New library file name and registered driver name; read the guide's install section.",
    },
    "dotnet": {
        "title": ".NET - Snowflake.Data",
        "registry": "nuget", "package": "Snowflake.Data", "new_major": None,
        "bd": "dotnet/behavior_differences", "tag": "snowflake-connector-net/",
        "changelog": "dotnet/CHANGELOG.md",
        "guides": [],
        "old_changelog": "https://raw.githubusercontent.com/snowflakedb/snowflake-connector-net/master/CHANGELOG.md",
        "new_pkg": "check NuGet and the dotnet/ folder of snowflakedb/drivers; may be unreleased",
    },
    "go": {
        "title": "Go - github.com/snowflakedb/gosnowflake",
        "registry": None, "package": "github.com/snowflakedb/gosnowflake", "new_major": None,
        "bd": None, "tag": None, "changelog": None, "guides": [],
        "old_changelog": "https://raw.githubusercontent.com/snowflakedb/gosnowflake/master/CHANGELOG.md",
        "new_pkg": "no Universal Driver release for Go known to this script; check the gosnowflake/ folder",
    },
}

REAL = ("allowed", "todo")
IMPACT_RANK = {"high": 0, "medium": 1, "low": 2}
SKIP_DIRS = {".git", ".hg", ".svn", "node_modules", ".venv", "venv", "env", ".env", "__pycache__", "target",
             "build", "dist", "out", "bin", "obj", ".gradle", ".idea", ".vscode", ".tox", ".nox", ".mypy_cache",
             ".pytest_cache", "site-packages", ".m2", "coverage", ".next", "vendor", ".terraform", "ud-migration"}
SRC_EXT = {".py", ".pyi", ".java", ".kt", ".kts", ".scala", ".groovy", ".clj", ".js", ".mjs", ".cjs", ".ts",
           ".tsx", ".jsx", ".c", ".cc", ".cpp", ".cxx", ".h", ".hpp", ".cs", ".vb", ".fs", ".go", ".rb", ".php",
           ".ini", ".cfg", ".conf", ".toml", ".yaml", ".yml", ".json", ".properties", ".xml", ".gradle", ".sbt",
           ".sh", ".bash", ".zsh", ".ps1", ".bat", ".cmd", ".env", ".sql", ".txt", ".config", ".csproj", ".mod"}
SRC_NAMES = {"Dockerfile", "Makefile", "Procfile", "Jenkinsfile", "Pipfile", ".npmrc", ".nvmrc", "odbc.ini",
             "odbcinst.ini", ".odbc.ini", ".odbcinst.ini", "jvm.config", "maven.config"}
MANIFESTS = {"package.json", "tsconfig.json", "jsconfig.json", "pom.xml", "pyproject.toml", "setup.cfg", "Cargo.toml",
             "composer.json", ".eslintrc.json", "angular.json"}
LOCKFILES = {"package-lock.json", "yarn.lock", "pnpm-lock.yaml", "poetry.lock", "Pipfile.lock", "uv.lock",
             "gradle.lockfile", "packages.lock.json", "go.sum", "Cargo.lock"}


# --------------------------------------------------------------------------- utils

def log(msg):
    print(msg, file=sys.stderr)


def _owned(p):
    """The current user owns `p` and nobody else can write to it. Windows has no st_uid; its per-user
    profile and temp dirs are not shared."""
    if os.name == "nt":
        return True
    try:
        st = Path(p).stat()
    except OSError:
        return False
    return st.st_uid == os.getuid() and not st.st_mode & 0o022


def _state_dir():
    base = os.environ.get("LOCALAPPDATA") if os.name == "nt" else os.environ.get("XDG_CACHE_HOME")
    d = Path(base or Path.home() / ".cache") / "ud-migration"
    d.mkdir(mode=0o700, parents=True, exist_ok=True)
    if not _owned(d):
        raise OSError(f"{d} is not private to the current user")
    return d


def _locator(project):
    key = hashlib.sha1(str(Path(project).resolve()).encode()).hexdigest()[:12]
    return _state_dir() / f"{key}.last"


def work_dir(args, fresh=False):
    """--out if given; else the dir the last `env`/`all` created for this project (or the cwd if it is a work
    dir); else a fresh unique dir from mkdtemp. Never a fixed name, so parallel runs cannot share files.
    A recorded dir is used only if the current user owns it and nobody else can write to it."""
    if getattr(args, "out", None):
        out = Path(args.out)
        out.mkdir(parents=True, exist_ok=True)
        return out
    if not fresh:
        if (Path.cwd() / "bds.json").exists() and _owned(Path.cwd()):
            return Path.cwd()
        try:
            loc = _locator(args.project)
            out = Path(read_text(loc).strip()) if loc.is_file() and _owned(loc) else None
        except OSError:
            out = None
        if out and out.is_dir() and _owned(out):
            return out
    name = re.sub(r"[^\w.-]", "_", Path(args.project).resolve().name)[:40] or "project"
    out = Path(tempfile.mkdtemp(prefix=f"ud-migration-{name}-"))
    try:
        loc = _locator(args.project)
        loc.write_text(str(out), encoding="utf-8")
        os.chmod(loc, 0o600)
    except OSError as e:
        log(f"[warn] cannot record the work dir ({e}); pass --out {out} to the later commands")
    return out


def http_get(url, accept=None, timeout=30, retries=2):
    headers = {"User-Agent": "ud-migrate-skill"}
    if accept:
        headers["Accept"] = accept
    token = os.environ.get("GITHUB_TOKEN") or os.environ.get("GH_TOKEN")
    if token and url.startswith("https://api.github.com/"):
        headers["Authorization"] = "Bearer " + token
    last = None
    for _ in range(retries + 1):
        try:
            with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=timeout) as r:
                return r.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as e:
            last = e
            if e.code in (404, 410):
                break
        except Exception as e:  # noqa: BLE001
            last = e
    raise RuntimeError(f"GET {url} failed: {last}")


def gh_api(path):
    """GitHub REST GET via urllib, falling back to the gh CLI (handles rate limits/auth)."""
    try:
        return json.loads(http_get(API + path, accept="application/vnd.github+json"))
    except RuntimeError as e:
        if shutil.which("gh"):
            p = subprocess.run(["gh", "api", "repos/" + REPO + path], capture_output=True, text=True, encoding="utf-8", errors="replace")
            if p.returncode == 0:
                return json.loads(p.stdout)
        raise e


def vkey(v):
    m = re.match(r"v?(\d+)(?:\.(\d+))?(?:\.(\d+))?(?:\.(\d+))?[-.]?(.*)$", v.strip())
    if not m:
        return (-1, 0, 0, 0, 0, v)
    nums = [int(x) if x else 0 for x in m.group(1, 2, 3, 4)]
    pre = m.group(5) or ""
    return (*nums, 1 if not pre else 0, pre)


def is_pre(v):
    return bool(re.search(r"[A-Za-z]", re.sub(r"^v", "", v)))


def major(v):
    m = re.match(r"\D*(\d+)", v or "")
    return int(m.group(1)) if m else None


def pick_new_version(versions, new_major):
    cands = [v for v in versions if major(v) is not None and new_major and major(v) >= new_major]
    stable = [v for v in cands if not is_pre(v)]
    pool = stable or cands
    return max(pool, key=vkey) if pool else None


def iter_files(root, out_dir=None):
    root = Path(root)
    out_dir = Path(out_dir).resolve() if out_dir else None
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS and not d.startswith(".venv")]
        if out_dir and Path(dirpath).resolve() == out_dir:
            dirnames[:] = []
            continue
        for fn in filenames:
            p = Path(dirpath) / fn
            if fn in LOCKFILES:
                continue
            if p.suffix.lower() in SRC_EXT or fn in SRC_NAMES or fn.startswith("requirements"):
                try:
                    if p.stat().st_size > 1_500_000:
                        continue
                except OSError:
                    continue
                yield p


def read_text(p):
    try:
        return Path(p).read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


def rel(p, root):
    try:
        return str(Path(p).resolve().relative_to(Path(root).resolve()))
    except ValueError:
        return str(p)


def one_line(s, limit=None):
    s = re.sub(r"\s+", " ", (s or "")).strip()
    if limit and len(s) > limit:
        s = s[: limit - 3] + "..."
    return s


# --------------------------------------------------------------------------- minimal YAML

_KEY = re.compile(r"^(\s*)([^\s#'\"][^:]*?|'[^']*'|\"[^\"]*\"):(?:\s+(.*?))?\s*$")


def _scalar(v):
    v = v.strip()
    if not v:
        return ""
    if v[0] == '"':
        try:
            return json.loads(v)
        except ValueError:
            return v.strip('"')
    if v[0] == "'":
        return v[1:-1].replace("''", "'") if v.endswith("'") else v[1:]
    v = re.sub(r"\s+#.*$", "", v)
    if v.startswith("[") and v.endswith("]"):
        return [_scalar(x) for x in v[1:-1].split(",") if x.strip()]
    if v in ("true", "True"):
        return True
    if v in ("false", "False"):
        return False
    if v in ("null", "~"):
        return None
    return v


def parse_yaml(text):
    """Subset of YAML used by the BD catalogs: nested maps, scalars, block scalars, simple lists."""
    lines = text.splitlines()
    n = len(lines)

    def indent(s):
        return len(s) - len(s.lstrip(" "))

    def skip(i):
        while i < n and (not lines[i].strip() or lines[i].lstrip().startswith("#")):
            i += 1
        return i

    def block(i, ind):
        i = skip(i)
        if i < n and lines[i].lstrip().startswith("- ") and indent(lines[i]) >= ind:
            out = []
            base = indent(lines[i])
            while i < n:
                i = skip(i)
                if i >= n or indent(lines[i]) != base or not lines[i].lstrip().startswith("- "):
                    break
                out.append(_scalar(lines[i].lstrip()[2:]))
                i += 1
            return out, i
        out = {}
        base = None
        while True:
            i = skip(i)
            if i >= n:
                break
            line = lines[i]
            cur = indent(line)
            if base is None:
                base = cur
            if cur < base or cur < ind:
                break
            if cur > base:
                i += 1
                continue
            m = _KEY.match(line)
            if not m:
                i += 1
                continue
            key = m.group(2).strip("'\"")
            val = m.group(3) or ""
            i += 1
            if val[:1] in ("|", ">") and re.fullmatch(r"[|>][+-]?\d*", val):
                buf = []
                while i < n and (not lines[i].strip() or indent(lines[i]) > cur):
                    buf.append(lines[i])
                    i += 1
                body = [b for b in buf if b.strip()]
                dd = min((indent(b) for b in body), default=0)
                txt = "\n".join(b[dd:] for b in buf).strip("\n")
                out[key] = re.sub(r"\n(?!\n)", " ", txt) if val[0] == ">" else txt
            elif val == "":
                j = skip(i)
                if j < n and (indent(lines[j]) > cur or
                              (indent(lines[j]) == cur and lines[j].lstrip().startswith("- "))):
                    out[key], i = block(j, indent(lines[j]))
                else:
                    out[key] = None
            else:
                cont = []
                while i < n and lines[i].strip() and indent(lines[i]) > cur and not _KEY.match(lines[i]):
                    cont.append(lines[i].strip())
                    i += 1
                out[key] = _scalar(" ".join([val] + cont)) if cont else _scalar(val)
        return out, i

    return block(0, 0)[0]


# --------------------------------------------------------------------------- detect

PY_REQ = re.compile(r"(?i)^\s*snowflake[-_]connector[-_]python(\[[^\]]*\])?\s*"
                    r"((?:===|==|>=|<=|~=|!=|<|>)\s*[^;#\s,]+(?:\s*,\s*(?:===|==|>=|<=|~=|!=|<|>)\s*[^;#\s,]+)*)?\s*(?:[;#]|$)")


def detect(project):
    root = Path(project)
    found = {}

    def add(drv, file, line_no, text, spec=None):
        d = found.setdefault(drv, {"driver": drv, "specs": [], "evidence": [], "installed": None})
        d["evidence"].append(f"{rel(file, root)}:{line_no}: {one_line(text, 160)}")
        if spec:
            d["specs"].append(spec)

    pom_props = {}
    for p in iter_files(root):
        name = p.name
        txt = read_text(p)
        if not txt:
            continue
        lines = txt.splitlines()
        low = name.lower()
        if name == "pom.xml":
            pom_props.update(dict(re.findall(r"<([\w.\-]+)>([^<]+)</\1>", txt)))
        for i, line in enumerate(lines, 1):
            if "snowflake" not in line.lower() and "libSnowflake" not in line:
                continue
            if (low.startswith("requirements") or low.endswith(".txt") or low in ("setup.py", "setup.cfg",
                    "pyproject.toml", "pipfile", "environment.yml", "environment.yaml", "tox.ini")):
                s = line.strip().strip("\"',")
                m = PY_REQ.match(s)
                if m:
                    add("python", p, i, line, (m.group(2) or "").strip() or "any")
                    continue
                m = re.match(r'(?i)^\s*["\']?snowflake[-_]connector[-_]python["\']?\s*=\s*(.+)', line)
                if m:
                    v = m.group(1)
                    mv = re.search(r'version\s*=\s*["\']([^"\']+)', v) if v.lstrip().startswith("{") else \
                        re.match(r'\s*["\']?([^"\'\s,}]+)', v)
                    add("python", p, i, line, mv.group(1) if mv else "?")
                    continue
            if name == "pom.xml" and re.search(r"<artifactId>\s*snowflake-jdbc(-thin|-fips)?\s*</artifactId>", line):
                start = txt.rfind("<dependency>", 0, sum(len(x) + 1 for x in lines[:i]))
                block = txt[start: txt.find("</dependency>", start) + 13] if start >= 0 else line
                mv = re.search(r"<version>\s*([^<\s]+)\s*</version>", block)
                add("jdbc", p, i, line, mv.group(1) if mv else "?")
                continue
            if name == "pom.xml" and re.search(r"<artifactId>\s*snowflake-jdbc-native", line):
                add("jdbc-new-already", p, i, line)
                continue
            if p.suffix in (".gradle", ".kts", ".sbt", ".toml") or name.endswith(".gradle.kts"):
                m = re.search(r"net\.snowflake[\"']?\s*[:%,]\s*[\"']?snowflake-jdbc(?:-thin|-fips)?[\"']?\s*[:%,]?\s*[\"']?([\w.\-${}]*)", line)
                if m or re.search(r"name\s*[:=]\s*[\"']snowflake-jdbc[\"']", line):
                    add("jdbc", p, i, line, (m.group(1) if m and m.group(1) else "?"))
                    continue
            if name == "package.json":
                m = re.search(r'"snowflake-sdk"\s*:\s*"([^"]+)"', line)
                if m:
                    add("nodejs", p, i, line, m.group(1))
                    continue
            if p.suffix in (".csproj", ".fsproj", ".vbproj", ".props") or name == "packages.config":
                m = re.search(r'(?i)Include="Snowflake\.Data"[^>]*?(?:Version="([^"]+)")?', line) or \
                    re.search(r'(?i)id="Snowflake\.Data"[^>]*?version="([^"]+)"', line)
                if m:
                    add("dotnet", p, i, line, m.group(1) or "?")
                    continue
            if name == "go.mod" and "snowflakedb/gosnowflake" in line:
                m = re.search(r"gosnowflake\S*\s+(v[\w.\-]+)", line)
                add("go", p, i, line, m.group(1) if m else "?")
                continue
            if re.search(r"libSnowflake\.(so|dylib)|SnowflakeDSIIDriver|simba\.snowflake\.ini|"
                         r"(?i:driver\s*=\s*\{?[^;}\n]*snowflake)|libsfodbc|sfodbc\.dll", line):
                ver = re.search(r"(?<![\d.])(\d+\.\d+\.\d+)(?![\d.])", line)
                add("odbc", p, i, line, ver.group(1) if ver and "snowflake" in line.lower() else None)
    # resolve ${prop} in pom versions
    if "jdbc" in found:
        found["jdbc"]["specs"] = [pom_props.get(s[2:-1], s) if s.startswith("${") else s
                                  for s in found["jdbc"]["specs"]]
    # installed versions in local envs
    for dist in list(root.glob("**/site-packages/snowflake_connector_python-*.dist-info"))[:3]:
        m = re.search(r"snowflake_connector_python-([^-]+)\.dist-info", dist.name)
        if m and "python" in found:
            found["python"]["installed"] = m.group(1)
    nm = root / "node_modules" / "snowflake-sdk" / "package.json"
    if nm.exists() and "nodejs" in found:
        try:
            found["nodejs"]["installed"] = json.loads(read_text(nm)).get("version")
        except ValueError:
            pass
    lock = root / "package-lock.json"
    if lock.exists() and "nodejs" in found and not found["nodejs"]["installed"]:
        try:
            pk = json.loads(read_text(lock)).get("packages", {}).get("node_modules/snowflake-sdk", {})
            found["nodejs"]["locked"] = pk.get("version")
        except ValueError:
            pass
    for d in found.values():
        d["evidence"] = d["evidence"][:25]
        pins = [s for s in d["specs"] if s and s not in ("?", "any")]
        m = None
        for s in pins:
            m = re.search(r"(\d+(?:\.\d+){0,3}(?:[-.]?[A-Za-z]+\.?\d*)?)", s)
            if m:
                break
        d["old_version"] = d.get("installed") or d.get("locked") or (m.group(1) if m else None)
        d["exact"] = bool(d.get("installed") or d.get("locked") or
                          (pins and re.fullmatch(r"(==|=)?\s*v?\d+(\.\d+){1,3}([-.]?[A-Za-z]+\.?\d*)?", pins[0].strip())))
        d["old_major"] = major(d["old_version"]) if d["old_version"] else None
    return found


@functools.lru_cache(maxsize=None)
def latest_new_version(drv):
    cfg = DRIVERS[drv]
    try:
        if cfg["registry"] == "pypi":
            vs = list(json.loads(http_get(f"https://pypi.org/pypi/{cfg['package']}/json"))["releases"])
            return pick_new_version(vs, cfg["new_major"])
        if cfg["registry"] == "npm":
            vs = list(json.loads(http_get(f"https://registry.npmjs.org/{cfg['package']}"))["versions"])
            return pick_new_version(vs, cfg["new_major"])
        if cfg["registry"] == "maven":
            g, a = cfg["package"].split(":")
            xml = http_get(f"https://repo1.maven.org/maven2/{g.replace('.', '/')}/{a}/maven-metadata.xml")
            vs = [v.text for v in ET.fromstring(xml).iter("version")]
            return pick_new_version(vs, cfg["new_major"])
        if cfg["registry"] == "sfc-repo":
            idx = http_get("https://sfc-repo.snowflakecomputing.com/odbc/linux/index.html")
            vs = re.findall(r'href="(\d[\w.\-]*)/index\.html"', idx)
            return pick_new_version(vs, cfg["new_major"])
    except Exception as e:  # noqa: BLE001
        log(f"[warn] registry lookup for {drv} failed: {e}")
    return None


def cmd_detect(args, quiet=False):
    out = work_dir(args)
    found = detect(args.project)
    found.pop("jdbc-new-already", None) if "jdbc" in found else None
    for drv, d in found.items():
        if drv in DRIVERS:
            d["new_version_latest"] = latest_new_version(drv)
            d["new_package"] = DRIVERS[drv]["new_pkg"]
    (out / "detect.json").write_text(json.dumps(found, indent=2), encoding="utf-8")
    if not quiet:
        print(json.dumps(found, indent=2))
        print(f"\n[written] {out / 'detect.json'}")
    return found


# --------------------------------------------------------------------------- fetch BDs

def resolve_ref(drv, new_version, explicit):
    cfg = DRIVERS[drv]
    if explicit:
        return explicit, "given with --ref"
    if not cfg["tag"]:
        return "main", "driver has no release tags"
    try:
        refs = gh_api("/git/matching-refs/tags/" + cfg["tag"].rstrip("/"))
        tags = [r["ref"][len("refs/tags/"):] for r in refs]
    except Exception as e:  # noqa: BLE001
        log(f"[warn] cannot list tags ({e}); using main")
        return "main", "tag listing failed"
    vers = {t[len(cfg["tag"]):]: t for t in tags if t.startswith(cfg["tag"])}
    if new_version and new_version in vers:
        return vers[new_version], f"release tag matching new version {new_version}"
    nm = cfg["new_major"]
    cands = [v for v in vers if nm is None or (major(v) or 0) >= nm]
    if new_version:
        le = [v for v in cands if vkey(v) <= vkey(new_version)]
        if le:
            v = max(le, key=vkey)
            return vers[v], f"no tag for {new_version}; closest older release tag {v}"
    if cands:
        v = max(cands, key=vkey)
        return vers[v], f"newest release tag {v} (new version unknown)"
    return "main", "no release tag found; main may describe unreleased behavior"


def list_bd_paths(drv, ref):
    bd = DRIVERS[drv]["bd"]
    if bd.endswith(".yaml"):
        return [bd]
    tree = gh_api(f"/git/trees/{urllib.parse.quote(ref, safe='')}?recursive=1")
    return sorted(t["path"] for t in tree.get("tree", [])
                  if t["path"].startswith(bd + "/") and t["path"].endswith((".yaml", ".yml")))


def sparse_clone(drv, ref, dest):
    bd = DRIVERS[drv]["bd"]
    if not shutil.which("git"):
        raise RuntimeError("git not available")
    dest = Path(dest)
    if dest.exists():
        shutil.rmtree(dest)
    url = f"https://github.com/{REPO}.git"
    env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0")
    subprocess.run(["git", "-c", "advice.detachedHead=false", "clone", "-q", "--depth", "1", "--filter=blob:none", "--sparse", "--branch", ref, url,
                    str(dest)], check=True, env=env)
    subprocess.run(["git", "-C", str(dest), "sparse-checkout", "set", "--no-cone", "/" + bd,
                    "/" + (DRIVERS[drv]["changelog"] or bd)], check=True, env=env, capture_output=True)
    return dest


def load_local_source(drv, src, ref=None):
    """--bd-source: a checkout of snowflakedb/drivers, the BD folder itself, or a single yaml file.
    For a git checkout with the requested ref (tag) available, reads that ref instead of the working tree."""
    src = Path(src)
    bd = DRIVERS[drv]["bd"]
    if ref and (src / ".git").exists() and shutil.which("git"):
        ls = subprocess.run(["git", "-C", str(src), "ls-tree", "-r", "--name-only", ref, "--", bd],
                            capture_output=True, text=True, encoding="utf-8", errors="replace")
        if ls.returncode == 0 and ls.stdout.strip():
            files = {}
            for pth in ls.stdout.split():
                if pth.endswith((".yaml", ".yml")):
                    files[pth] = subprocess.run(["git", "-C", str(src), "show", f"{ref}:{pth}"],
                                                capture_output=True, text=True, encoding="utf-8", errors="replace").stdout
            return files, src
        log(f"[warn] ref {ref} not in {src}; reading its working tree instead")
    if src.is_file():
        return {str(src.name): read_text(src)}, src.parent
    base = src / bd if (src / bd).exists() else src
    if base.is_file():
        return {bd: read_text(base)}, src
    files = {}
    for p in sorted(base.rglob("*.y*ml")):
        files[bd + "/" + str(p.relative_to(base))] = read_text(p)
    return files, src


CAT_WORDS = [
    ("put-get", r"\b(PUT|GET|PUT/GET|upload\w*|download\w*|stage|file transfer|compression|presigned)\b"),
    ("auth", r"\b(auth\w*|login|password|private ?key|privateKey\w*|mfa|sso|oauth|jwt|okta|credential\w*|wif|"
             r"oidc|PAT|externalbrowser|token cache)\b"),
    ("types", r"\b(types?|number|decimal|float|date|time|timestamp|variant|json|bigint|integer|string|binary|"
              r"boolean|array|object|vector|precision|scale|timezone|NaN|infinity|fetchAsString)\b"),
    ("errors", r"\b(error\w*|exception|sqlstate|sqlState|code|throws?|raises?|rejects?)\b"),
    ("config", r"\b(log\w*|config\w*|configure|proxy|ocsp|crl|tls|ssl|env|environment)\b"),
    ("metadata", r"\b(metadata|columns?|describe|rowtype|getColumn\w*)\b"),
    ("query", r"\b(execute\w*|statements?|query|queries|binds?|binding|batch|stream\w*|rows?|fetch\w*|cursor|"
              r"results?|asyncExec)\b"),
    ("connection", r"\b(connect\w*|pool\w*|session\w*|close|destroy|keep.?alive|options?|host|account)\b"),
]


def guess_category(text):
    for cat, rx in CAT_WORDS:
        if re.search(rx, text, 0 if cat == "put-get" else re.I):
            return cat
    return "other"


SAME_RX = re.compile(r"(?i)^\W*(the )?same\b|same as (the )?(old|reference|legacy|previous|snowflake-[\w-]+|[23]\.x)|"
                     r"match(es|ing)? (the )?(old|reference|legacy|previous|[23]\.x)|no longer a difference|"
                     r"identical to (the )?(old|reference|legacy)|like the (old|reference|legacy) driver")


def classify(status, new, description):
    """real = shipped difference; check = may still differ from the old driver; same = text says no difference."""
    if status in REAL:
        return "real"
    if status == "fixed":
        return "same" if SAME_RX.search(new) or SAME_RX.search(description[:400]) else "check"
    return "check"


def normalize_entry(eid, cat, d, ref, path):
    def s(k):
        v = d.get(k)
        return "" if v is None else str(v)
    status = s("status").strip().lower() or "unknown"
    return {
        "effective": classify(status, s("new_driver_behavior"), s("description")),
        "id": eid, "category": cat, "name": one_line(s("name")), "status": status,
        "type": s("type") or "unknown", "impact": (s("impact") or "unknown").lower(),
        "breaking": str(d.get("is_breaking_change")).lower() == "true",
        "legacy_id": s("legacy_id"), "old": s("old_driver_behavior"), "new": s("new_driver_behavior"),
        "description": s("description"), "rationale": s("status_rationale") or s("rationale"),
        "url": BLOB.format(ref=ref, path=path),
    }


def parse_entries(drv, files, ref):
    entries = []
    bd = DRIVERS[drv]["bd"]
    for path, text in files.items():
        try:
            data = parse_yaml(text)
        except Exception as e:  # noqa: BLE001
            log(f"[warn] cannot parse {path}: {e}")
            continue
        if isinstance(data, dict) and isinstance(data.get("behavior_differences"), dict):
            for k, d in data["behavior_differences"].items():
                if isinstance(d, dict):
                    cat = guess_category(str(d.get("name", "")))
                    entries.append(normalize_entry(f"BD#{k}", cat, d, ref, path))
        elif isinstance(data, dict) and "name" in data:
            relp = path[len(bd) + 1:] if path.startswith(bd + "/") else path
            eid = re.sub(r"\.ya?ml$", "", relp)
            cat = eid.split("/")[0] if "/" in eid else guess_category(str(data.get("name", "")))
            entries.append(normalize_entry(eid, cat, data, ref, path))
    return entries


def sort_key(e):
    return (e["category"], IMPACT_RANK.get(e["impact"], 3), not e["breaking"], e["id"])


TYPE_SHORT = {"api_incompatibility": "api", "enhancement": "enh", "bugfix": "bugfix", "bug": "bug"}


def write_digests(drv, ref, why, entries, out):
    real = sorted([e for e in entries if e["effective"] == "real"], key=sort_key)
    fixed_check = sorted([e for e in entries if e["effective"] == "check" and e["status"] == "fixed"], key=sort_key)
    unknown = sorted([e for e in entries if e["effective"] == "check" and e["status"] != "fixed"], key=sort_key)
    counts = {}
    for e in entries:
        counts[e["status"]] = counts.get(e["status"], 0) + 1
    bd = DRIVERS[drv]["bd"]
    src = f"https://github.com/{REPO}/tree/{ref}/{bd}" if not bd.endswith(".yaml") else BLOB.format(ref=ref, path=bd)
    hdr = [f"# Behavior differences: {DRIVERS[drv]['title']}",
           f"Source: {src}  (ref `{ref}`: {why})",
           "Counts by status: " + ", ".join(f"{k} {v}" for k, v in sorted(counts.items())),
           "Sections: (1) allowed/todo = real differences in the shipped new driver; (2) fixed entries whose text "
           "still describes a new behavior different from the old one (the 'fix' may be spec compliance, so the "
           "old driver can still differ: verify). fixed entries saying 'same as the old driver' are omitted. "
           f"Unreviewed (status unknown): {len(unknown)} entries in bd_unknown.md.",
           "Columns: id | impact | B = breaking | type | name.   "
           "Full text: `ud_migrate.py show <id>` or grep -A8 '^### <id>' bd_details.md", ""]
    if len(unknown) > len(real):
        hdr.append("NOTE: most entries are unreviewed for this driver; treat bd_unknown.md entries as candidates too.\n")
    lines = list(hdr)
    for title, group in (("", real), ("FIXED BUT STILL DIFFERENT? ", fixed_check)):
        cat = None
        for e in group:
            if e["category"] != cat:
                cat = e["category"]
                lines.append(f"\n## {title}{cat} ({sum(1 for x in group if x['category'] == cat)})")
            flag = "B" if e["breaking"] else "-"
            st = "" if e["status"] == "allowed" else f" [{e['status'].upper()}]"
            lines.append(f"- {e['id']} | {e['impact']} | {flag} | {TYPE_SHORT.get(e['type'], e['type'])} | "
                         f"{e['name']}{st}")
    (out / "bd_index.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    real = real + fixed_check

    def detail(e, with_rationale=False):
        d = [f"### {e['id']}",
             f"{e['name']} | status {e['status']} | impact {e['impact']} | breaking {'yes' if e['breaking'] else 'no'}"
             f" | type {e['type']}" + (f" | legacy_id {e['legacy_id']}" if e["legacy_id"] else ""),
             f"OLD: {one_line(e['old'])}", f"NEW: {one_line(e['new'])}"]
        if e["description"]:
            d.append(f"NOTE: {one_line(e['description'])}")
        if with_rationale and e["rationale"]:
            d.append(f"RATIONALE: {one_line(e['rationale'])}")
        d.append(f"URL: {e['url']}")
        return "\n".join(d)

    (out / "bd_details.md").write_text("\n\n".join(detail(e) for e in real) + "\n", encoding="utf-8")
    (out / "bd_unknown.md").write_text(
        "# Unreviewed entries (status unknown): may or may not be real differences. Check only if the scan hits them.\n\n"
        + "\n\n".join(detail(e) for e in unknown) + "\n", encoding="utf-8")
    (out / "bds.json").write_text(json.dumps({"driver": drv, "ref": ref, "entries": entries}, indent=1), encoding="utf-8")
    return real, unknown, counts


def html_to_text(page):
    root_tag = "article" if "<article" in page else "main"

    class P(html.parser.HTMLParser):
        def __init__(self):
            super().__init__(convert_charrefs=True)
            self.out, self.skip, self.pre, self.inside = [], 0, 0, 0
            self.started = False

        def handle_starttag(self, tag, attrs):
            a = dict(attrs)
            if tag == root_tag:
                self.started = True
                self.inside += 1
            if tag in ("script", "style", "svg", "nav", "button", "footer", "noscript") or \
                    "headerlink" in (a.get("class") or ""):
                self.skip += 1
                return
            if not self.inside or self.skip:
                return
            if re.fullmatch(r"h[1-6]", tag):
                self.out.append("\n\n" + "#" * int(tag[1]) + " ")
            elif tag in ("p", "div", "section", "tr", "dt", "dd", "blockquote"):
                self.out.append("\n")
            elif tag == "li":
                self.out.append("\n- ")
            elif tag == "br":
                self.out.append("\n")
            elif tag in ("td", "th"):
                self.out.append(" | ")
            elif tag == "pre":
                self.pre += 1
                self.out.append("\n```\n")
            elif tag == "code" and not self.pre:
                self.out.append("`")

        def handle_endtag(self, tag):
            if tag in ("script", "style", "svg", "nav", "button", "footer", "noscript"):
                self.skip = max(0, self.skip - 1)
                return
            if tag == "a" and self.skip:
                self.skip = max(0, self.skip - 1)
                return
            if tag == root_tag and self.inside:
                self.inside -= 1
            if not self.inside or self.skip:
                return
            if tag == "pre":
                self.pre = max(0, self.pre - 1)
                self.out.append("\n```\n")
            elif tag == "code" and not self.pre:
                self.out.append("`")
            elif re.fullmatch(r"h[1-6]", tag) or tag in ("p", "table"):
                self.out.append("\n")

        def handle_data(self, data):
            if self.inside and not self.skip:
                self.out.append(data if self.pre else re.sub(r"\s+", " ", data))

    p = P()
    p.feed(page)
    if not p.started:
        p = P()
        p.started = True
        p.inside = 1
        p.feed(page)
    txt = "".join(p.out)
    txt = re.sub(r"[ \t]+\n", "\n", txt)
    txt = re.sub(r"\n{3,}", "\n\n", txt)
    return txt.strip() + "\n"


def fetch_doc(url, out):
    slug = re.sub(r"[^a-z0-9]+", "-", urllib.parse.urlparse(url).path.lower()).strip("-")[-60:]
    dest = Path(out) / f"guide-{slug}.md"
    txt = f"Source: {url}\n\n" + html_to_text(http_get(url))
    dest.write_text(txt, encoding="utf-8")
    heads = [f"  L{i}: {l.strip()}" for i, l in enumerate(txt.splitlines(), 1) if re.match(r"#{1,3} ", l)]
    return dest, heads


def cmd_fetch(args, detected=None, quiet=False):
    out = work_dir(args)
    drv = args.driver
    if not drv:
        detected = detected or cmd_detect(args, quiet=True)
        drv = next((k for k in detected if k in DRIVERS), None)
        if not drv:
            sys.exit("No Snowflake driver detected; pass --driver {python,jdbc,nodejs,odbc,dotnet,go}")
    cfg = DRIVERS[drv]
    new_version = args.new_version or (detected or {}).get(drv, {}).get("new_version_latest") or latest_new_version(drv)
    report = {"driver": drv, "new_version": new_version, "notes": []}
    if cfg["bd"]:
        ref, why = resolve_ref(drv, new_version, args.ref)
        report.update(ref=ref, ref_reason=why)
        files = {}
        try:
            if args.bd_source:
                files, _ = load_local_source(drv, args.bd_source, ref)
                why += f"; read from local source {args.bd_source}"
            else:
                paths = list_bd_paths(drv, ref)
                with concurrent.futures.ThreadPoolExecutor(16) as ex:
                    res = ex.map(lambda pth: (pth, http_get(RAW.format(ref=ref, path=pth))), paths)
                    files = dict(res)
        except Exception as e:  # noqa: BLE001
            log(f"[warn] API/raw download failed ({e}); trying a sparse git clone")
            try:
                dest = sparse_clone(drv, ref, out / "repo")
                files, _ = load_local_source(drv, dest)
            except Exception as e2:  # noqa: BLE001
                report["notes"].append(f"BD download failed: {e2}. Use the migration guide(s) instead, or rerun "
                                       f"with --bd-source <local checkout of {REPO} or BD yaml>.")
        if files:
            entries = parse_entries(drv, files, ref)
            real, unknown, counts = write_digests(drv, ref, why, entries, out)
            report.update(bd_counts=counts, bd_files=len(files))
        if cfg["changelog"]:
            try:
                cl = http_get(RAW.format(ref=ref, path=cfg["changelog"]))
                (out / "changelog-new.md").write_text(cl, encoding="utf-8")
                report["changelog"] = str(out / "changelog-new.md")
            except Exception as e:  # noqa: BLE001
                local = out / "repo" / cfg["changelog"]
                if local.exists():
                    shutil.copy(local, out / "changelog-new.md")
                    report["changelog"] = str(out / "changelog-new.md")
                else:
                    report["notes"].append(f"changelog fetch failed: {e}")
        if drv != "go":
            try:
                ts = http_get(RAW.format(ref="main", path=f"docs/troubleshooting/wrappers/{drv}.md"))
                (out / "troubleshooting.md").write_text(ts, encoding="utf-8")
                report["troubleshooting"] = str(out / "troubleshooting.md")
            except Exception:  # noqa: BLE001
                pass
    else:
        report["notes"].append("No behavior-difference catalog for this driver; rely on the changelog/guide.")
    guides = list(cfg["guides"])
    old_major = (detected or {}).get(drv, {}).get("old_major")
    if args.old_major:
        old_major = args.old_major
    if old_major == 3 and cfg.get("guides_old_major_3"):
        guides = cfg["guides_old_major_3"] + guides
    report["guides"] = []
    if not args.no_guides:
        year = time.gmtime().tm_year
        for g in guides:
            # A release-notes page for a new year appears with that year's first release.
            urls = [g.format(year=year), g.format(year=year - 1)] if "{year}" in g else [g]
            err = None
            for u in urls:
                try:
                    dest, heads = fetch_doc(u, out)
                    report["guides"].append({"url": u, "file": str(dest), "bytes": dest.stat().st_size,
                                             "headings": heads[:60]})
                    break
                except Exception as e:  # noqa: BLE001
                    err = err or e
            else:
                report["notes"].append(f"guide fetch failed {urls[0]}: {err}")
    (out / "fetch.json").write_text(json.dumps(report, indent=2), encoding="utf-8")
    if not quiet:
        print(json.dumps({k: v for k, v in report.items() if k != "guides"}, indent=2))
        for g in report["guides"]:
            print(f"guide {g['file']} ({g['bytes']} B)\n" + "\n".join(g["headings"]))
        print(f"[written] {out}/bd_index.md bd_details.md bd_unknown.md bds.json")
    return report


# --------------------------------------------------------------------------- deps

PY_IMPORT_ALIASES = {"pyjwt": "jwt", "pyopenssl": "OpenSSL", "python-dateutil": "dateutil", "pyyaml": "yaml",
                     "beautifulsoup4": "bs4", "pillow": "PIL", "scikit-learn": "sklearn", "protobuf": "google.protobuf",
                     "typing-extensions": "typing_extensions", "charset-normalizer": "charset_normalizer",
                     "importlib-metadata": "importlib_metadata"}


def _req_name(r):
    return re.split(r"[\s;<>=!~\[(]", r.strip(), maxsplit=1)[0].lower().replace("_", "-")


def py_meta(pkg, ver):
    info = json.loads(http_get(f"https://pypi.org/pypi/{pkg}/{ver}/json"))["info"]
    core, extras = {}, {}
    for r in info.get("requires_dist") or []:
        m = re.search(r"extra\s*==\s*['\"]([^'\"]+)", r)
        name = _req_name(r)
        if m:
            req, _, marker = r.partition(";")
            marker = re.sub(r"\s*(and\s+)?extra\s*==\s*['\"][^'\"]+['\"]\s*(and\s+)?", " ", marker).strip()
            extras.setdefault(m.group(1), set()).add(re.sub(r"\s+", "", req) + (f" ; {marker}" if marker else ""))
        else:
            core[name] = r
    return {"requires_python": info.get("requires_python"), "core": core, "extras": extras}


def npm_meta(pkg, ver):
    d = json.loads(http_get(f"https://registry.npmjs.org/{pkg}/{ver}"))
    return {"engines": d.get("engines"), "core": d.get("dependencies") or {},
            "optional": d.get("optionalDependencies") or {}, "peer": d.get("peerDependencies") or {}}


def maven_meta(ga, ver):
    g, a = ga.split(":")
    pom = http_get(f"https://repo1.maven.org/maven2/{g.replace('.', '/')}/{a}/{ver}/{a}-{ver}.pom")
    pom = re.sub(r"\sxmlns=\"[^\"]+\"", "", pom, count=1)
    root = ET.fromstring(pom)
    deps = {}
    for d in root.iter("dependency"):
        scope = (d.findtext("scope") or "compile").strip()
        if scope in ("test", "provided", "system") or (d.findtext("optional") or "").strip() == "true":
            continue
        deps[f"{d.findtext('groupId')}:{d.findtext('artifactId')}"] = d.findtext("version") or ""
    return {"core": deps}


def project_imports(project, lang):
    pats = {"python": None,
            "nodejs": r"(?:require\(\s*|\bfrom\s+|import\(\s*|^\s*import\s+)['\"]([^'\"\s]+)['\"]",
            "jdbc": r"^\s*import\s+(?:static\s+)?([\w.]+)"}
    exts = {"python": (".py",), "nodejs": (".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx"),
            "jdbc": (".java", ".kt", ".scala", ".groovy")}[lang]
    hits = {}
    for p in iter_files(project):
        if p.suffix not in exts:
            continue
        for i, line in enumerate(read_text(p).splitlines(), 1):
            if lang == "python":
                m = re.match(r"\s*from\s+([A-Za-z_][\w.]*)\s+import\b", line)
                names = [m.group(1)] if m else []
                m = re.match(r"\s*import\s+(.+)", line)
                if m:
                    names += [x.split()[0] for x in m.group(1).split("#")[0].split(",") if x.strip()]
            else:
                names = [m.group(1) for m in re.finditer(pats[lang], line)]
            for name in names:
                hits.setdefault(name, []).append(f"{rel(p, project)}:{i}")
    return hits


def _major_cap(spec):
    """Exclusive upper bound on the major version from a requirement specifier; None = no upper bound."""
    caps = []
    for op, v, rest in re.findall(r"(<=|<|~=|==)\s*v?(\d+)((?:\.[\d*]+)*)", spec.split(";")[0]):
        whole_major = op == "<" and re.fullmatch(r"(\.0)*", rest or "")
        caps.append(int(v) + (0 if whole_major else 1))
    return min(caps) if caps else None


def py_major_bumps(a, b, used_extras, imports, declared):
    def specs(meta):
        out = {}
        for r in meta["core"].values():
            out.setdefault(_req_name(r), []).append(r)
        for ex in used_extras:
            for r in meta["extras"].get(ex, set()):
                out.setdefault(_req_name(r), []).append(r + f"  [via extra {ex}]")
        return out
    old, new = specs(a), specs(b)
    res = []
    for dist in sorted(set(old) & set(new)):
        ocaps = [_major_cap(x) for x in old[dist]]
        if not ocaps or any(c is None for c in ocaps):
            continue
        ocap = max(ocaps)
        ncaps = [_major_cap(x) for x in new[dist]]
        if any(c is None or c > ocap for c in ncaps):
            mod = PY_IMPORT_ALIASES.get(dist, dist.replace("-", "_")).split(".")[0]
            used = [loc for name, ls in imports.items() if name.split(".")[0] == mod for loc in ls][:3]
            res.append(f"- {dist}: old driver capped it below {ocap}.0; new driver allows >= {ocap}.0 "
                       f"({'; '.join(sorted(set(x.split('  [')[0] for x in new[dist])))[:160]})"
                       + (f"; code imports it at {', '.join(used)}" if used else "")
                       + ("; the project declares it too (check that pin)" if dist in declared else
                          f"; a fresh install picks the new major unless you pin {dist}<{ocap}"))
    return res


def declared_deps(project, lang):
    names = set()
    root = Path(project)
    if lang == "python":
        for p in iter_files(root):
            if p.name.startswith("requirements") or p.name in ("pyproject.toml", "setup.py", "setup.cfg", "Pipfile"):
                for line in read_text(p).splitlines():
                    s = line.strip().strip("\"',")
                    if s and not s.startswith(("#", "-", "[")):
                        names.add(_req_name(s))
    elif lang == "nodejs":
        pj = root / "package.json"
        if pj.exists():
            d = json.loads(read_text(pj))
            for k in ("dependencies", "devDependencies", "optionalDependencies", "peerDependencies"):
                names.update((d.get(k) or {}).keys())
    elif lang == "jdbc":
        for p in iter_files(root):
            if p.name == "pom.xml" or p.suffix in (".gradle", ".kts"):
                t = read_text(p)
                for g, a in re.findall(r"<groupId>([^<]+)</groupId>\s*<artifactId>([^<]+)</artifactId>", t):
                    names.add(f"{g.strip()}:{a.strip()}")
                for g, a in re.findall(r"['\"]([\w.\-]+):([\w.\-]+):", t):
                    names.add(f"{g}:{a}")
    return names


def cmd_deps(args, detected=None, quiet=False):
    out = work_dir(args)
    if not detected and (out / "detect.json").exists():
        detected = json.loads((out / "detect.json").read_text())
    detected = detected or detect(args.project)
    drv = args.driver or next((k for k in detected if k in DRIVERS), None)
    d = detected.get(drv, {})
    old = args.old_version or d.get("old_version")
    new = args.new_version or d.get("new_version_latest") or latest_new_version(drv)
    if old and not args.old_version and not d.get("exact", True) and drv in ("python", "nodejs"):
        try:
            reg = (f"https://pypi.org/pypi/{DRIVERS[drv]['package']}/json" if drv == "python"
                   else f"https://registry.npmjs.org/{DRIVERS[drv]['package']}")
            vs = json.loads(http_get(reg))["releases" if drv == "python" else "versions"]
            same = [v for v in vs if major(v) == major(old) and not is_pre(v) and vkey(v) >= vkey(old)]
            if same:
                resolved = max(same, key=vkey)
                note = f"(range spec; compared with newest release in that major: {resolved})"
                old = resolved
            else:
                note = None
        except Exception:  # noqa: BLE001
            note = None
    else:
        note = None
    lines = [f"# Dependency / packaging diff: {drv}  old={old}  new={new}", note or ""]
    try:
        if drv == "python":
            pkg = DRIVERS[drv]["package"]
            if not old or not re.match(r"^\d", old):
                vs = json.loads(http_get(f"https://pypi.org/pypi/{pkg}/json"))["releases"]
                old = max((v for v in vs if (major(v) or 99) < 5 and not is_pre(v)), key=vkey)
                lines.append(f"(old version not pinned; compared with latest pre-5 release {old})")
            a, b = py_meta(pkg, old), py_meta(pkg, new)
            lines.append(f"requires_python: {a['requires_python']} -> {b['requires_python']}")
            dropped = sorted(set(a["core"]) - set(b["core"]))
            added = sorted(set(b["core"]) - set(a["core"]))
            lines.append("core deps dropped by the new driver: " + (", ".join(dropped) or "none"))
            lines.append("core deps added: " + (", ".join(b["core"][x] for x in added) or "none"))
            gone = sorted(set(a["extras"]) - set(b["extras"]))
            lines.append(f"extras old: {sorted(a['extras'])}  new: {sorted(b['extras'])}  removed: {gone or 'none'}")
            for ex in sorted(set(a["extras"]) & set(b["extras"])):
                if a["extras"][ex] != b["extras"][ex]:
                    lines.append(f"  extra [{ex}] old: {sorted(a['extras'][ex])} new: {sorted(b['extras'][ex])}")
            imports = project_imports(args.project, "python")
            declared = declared_deps(args.project, "python")
            lines.append("\n## Packages the project imports that only the OLD driver pulled in (declare them explicitly):")
            n = 0
            for dist in dropped + sorted({_req_name(x) for e in gone for x in a["extras"].get(e, set())}):
                mod = PY_IMPORT_ALIASES.get(dist, dist.replace("-", "_"))
                top = mod.split(".")[0]
                locs = [loc for name, ls in imports.items() if name == mod or name.split(".")[0] == top for loc in ls]
                if locs and dist not in declared:
                    n += 1
                    lines.append(f"- {dist} (import {mod}) used at {', '.join(locs[:5])} - not declared")
            lines.append("none found" if not n else "")
            used_extras = set()
            for ev in d.get("evidence", []):
                for grp in re.findall(r"snowflake[-_]connector[-_]python\s*\[([^\]]+)\]", ev, re.I):
                    used_extras.update(x.strip() for x in grp.split(","))
            lines.append("\n## Third-party packages that can jump a MAJOR version with the new driver "
                         "(their own behavior changes are migration findings):")
            bumps = py_major_bumps(a, b, used_extras, imports, declared)
            lines += bumps or ["none found"]
            lines.append("\n## Other declared packages that constrain the driver version:")
            lines += python_ecosystem_pins(declared, pkg, new) or ["none found"]
        elif drv == "nodejs":
            pkg = DRIVERS[drv]["package"]
            if not old or not re.match(r"^\d", old):
                vs = json.loads(http_get(f"https://registry.npmjs.org/{pkg}"))["versions"]
                old = max((v for v in vs if (major(v) or 99) < 4 and not is_pre(v)), key=vkey)
                lines.append(f"(old version not pinned; compared with latest pre-4 release {old})")
            a, b = npm_meta(pkg, old), npm_meta(pkg, new)
            lines.append(f"engines: {a['engines']} -> {b['engines']}")
            dropped = sorted(set(a["core"]) - set(b["core"]))
            lines.append("deps dropped: " + (", ".join(dropped) or "none"))
            lines.append("deps added: " + (", ".join(sorted(set(b["core"]) - set(a["core"]))) or "none"))
            lines.append("optionalDependencies new: " + (", ".join(sorted(b["optional"])) or "none")
                         + "  (native addons: never install with --omit=optional/--no-optional; install on the target OS)")
            imports = project_imports(args.project, "nodejs")
            declared = declared_deps(args.project, "nodejs")
            lines.append("\n## Packages the project imports that only the OLD driver pulled in (declare them explicitly):")
            n = 0
            for dep in dropped:
                locs = [loc for name, ls in imports.items() if name == dep or name.startswith(dep + "/") for loc in ls]
                if locs and dep not in declared:
                    n += 1
                    lines.append(f"- {dep} used at {', '.join(locs[:5])} - not declared")
            deep = [loc for name, ls in imports.items() if name.startswith(pkg + "/") for loc in ls]
            if deep:
                lines.append(f"- deep imports into {pkg}/... (internal paths may not exist in the new package): "
                             + ", ".join(deep[:8]))
                n += 1
            lines.append("none found" if not n else "")
        elif drv == "jdbc":
            olds = [x for x in [old] if x] or ["?"]
            ga_old = "net.snowflake:snowflake-jdbc"
            a = maven_meta(ga_old, olds[0]) if olds[0] != "?" else {"core": {}}
            b = maven_meta(DRIVERS[drv]["package"], new)
            lines.append(f"old {ga_old}:{olds[0]} runtime deps: {a['core'] or 'none (shaded jar)'}")
            lines.append(f"new {DRIVERS[drv]['package']}:{new} runtime deps: {b['core'] or 'none'}")
            declared = declared_deps(args.project, "jdbc")
            clash = [k for k in b["core"] if k in declared]
            lines.append("project also declares (check version alignment): " + (", ".join(clash) or "none"))
            lines.append("artifact variants: classifier jars per OS, `-all` fat jar (no classifier), `-fips` variants: "
                         f"https://repo1.maven.org/maven2/net/snowflake/snowflake-jdbc-native/{new}/")
            imports = project_imports(args.project, "jdbc")
            internal = sorted({n for n in imports if n.startswith(("net.snowflake.client.core",
                                                                   "net.snowflake.client.jdbc.internal",
                                                                   "net.snowflake.client.internal"))})
            sf = sorted({n for n in imports if n.startswith(("net.snowflake", "com.snowflake"))})
            lines.append("\n## Snowflake classes the project imports (each must exist in the new jar):")
            lines += [f"- {n}  ({', '.join(imports[n][:3])})" for n in sf] or ["none"]
            if internal:
                lines.append("internal (non-API) imports, likely gone: " + ", ".join(internal))
        elif drv == "odbc":
            for plat in ("linux", "linuxaarch64", "macaarch64", "mac64", "win64"):
                try:
                    idx = http_get(f"https://sfc-repo.snowflakecomputing.com/odbc/{plat}/{new}/index.html")
                    files = re.findall(r'href="([^"/]+\.(?:tgz|tar\.gz|rpm|deb|msi|dmg|pkg|zip))"', idx)
                    lines.append(f"{plat}/{new}: {', '.join(files) or '(listing empty)'}")
                except Exception as e:  # noqa: BLE001
                    lines.append(f"{plat}/{new}: not listed ({e.__class__.__name__})")
        else:
            lines.append("No registry diff implemented for this driver; read its changelog.")
    except Exception as e:  # noqa: BLE001
        lines.append(f"[warn] dependency diff incomplete: {e}")
    if drv in ("python", "jdbc", "nodejs") and new:
        lines.append(f"\n## Driver imports that do NOT exist in the new package {new} (compile/import errors):")
        try:
            miss = surface_check(drv, new, args.project)
            lines += miss or ["none (every imported driver module/class/path exists; names inside modules unchecked)"]
        except Exception as e:  # noqa: BLE001
            lines.append(f"[warn] could not list the new package: {e}")
    (out / "deps.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    if not quiet:
        print("\n".join(lines))
    return lines


def http_range(url, start, end):
    req = urllib.request.Request(url, headers={"User-Agent": "ud-migrate-skill", "Range": f"bytes={start}-{end}"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read(), r.status


def remote_zip_names(url):
    """List entries of a remote zip/jar/wheel by reading only its central directory (HTTP Range)."""
    req = urllib.request.Request(url, method="HEAD", headers={"User-Agent": "ud-migrate-skill"})
    with urllib.request.urlopen(req, timeout=30) as r:
        size = int(r.headers["Content-Length"])
    tail, status = http_range(url, max(0, size - 65536), size - 1)
    whole = tail if status != 206 else None
    i = tail.rfind(b"PK\x05\x06")
    if i < 0:
        raise RuntimeError("zip end record not found")
    cd_size, cd_off = struct.unpack("<II", tail[i + 12:i + 20])
    if cd_off == 0xFFFFFFFF:
        j = tail.rfind(b"PK\x06\x06")
        cd_size, cd_off = struct.unpack("<QQ", tail[j + 40:j + 56])
    cd = whole[cd_off:cd_off + cd_size] if whole is not None else http_range(url, cd_off, cd_off + cd_size - 1)[0]
    names, k = [], 0
    while cd[k:k + 4] == b"PK\x01\x02":
        nlen, xlen, clen = struct.unpack("<HHH", cd[k + 28:k + 34])
        names.append(cd[k + 46:k + 46 + nlen].decode("utf-8", "replace"))
        k += 46 + nlen + xlen + clen
    return names


def new_package_files(drv, new):
    """File list of the new driver package (for checking that imported modules/classes still exist)."""
    if drv == "jdbc":
        url = (f"https://repo1.maven.org/maven2/net/snowflake/snowflake-jdbc-native/{new}/"
               f"snowflake-jdbc-native-{new}-linux-x86_64.jar")
        return remote_zip_names(url)
    if drv == "python":
        urls = json.loads(http_get(f"https://pypi.org/pypi/snowflake-connector-python/{new}/json"))["urls"]
        whl = [u["url"] for u in urls if u["filename"].endswith(".whl")]
        whl.sort(key=lambda u: ("manylinux" not in u, "x86_64" not in u))
        return remote_zip_names(whl[0])
    if drv == "nodejs":
        import io
        import tarfile
        tb = json.loads(http_get(f"https://registry.npmjs.org/snowflake-sdk/{new}"))["dist"]["tarball"]
        with urllib.request.urlopen(urllib.request.Request(tb, headers={"User-Agent": "ud-migrate-skill"}),
                                    timeout=60) as r:
            raw = r.read()
        with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as t:
            return [re.sub(r"^package/", "", m.name) for m in t.getmembers()]
    return []


def surface_check(drv, new, project):
    """Driver imports in the project whose module/class/file is absent from the new package."""
    files = set(new_package_files(drv, new))
    missing = []
    if drv == "jdbc":
        classes = {f[:-6].replace("/", ".").replace("$", ".") for f in files if f.endswith(".class")}
        pkgs = {c.rsplit(".", 1)[0] for c in classes}
        for name, locs in project_imports(project, "jdbc").items():
            if not name.startswith(("net.snowflake", "com.snowflake")):
                continue
            ok = (name[:-2] in pkgs) if name.endswith(".*") else (name in classes or name in pkgs or
                                                                   name.rsplit(".", 1)[0] in classes)
            if not ok:
                simple = name.rsplit(".", 1)[-1]
                moved = sorted(c for c in classes if c.endswith("." + simple) and c.startswith("net.snowflake"))
                hint = f" -> same name in new jar: {', '.join(moved[:3])}" if moved else " -> no class with that name"
                missing.append(f"- {name}  ({', '.join(locs[:3])}){hint}")
    elif drv == "python":
        mods = set()
        for f in files:
            if f.endswith((".py", ".pyi")) or ".so" in f or f.endswith(".pyd"):
                m = re.sub(r"(/__init__)?\.(py|pyi)$|\.cpython.*$|\.abi3.*$|\.pyd$", "", f).replace("/", ".")
                mods.add(m)
        for name, locs in project_imports(project, "python").items():
            if not name.startswith("snowflake.connector"):
                continue
            if name not in mods:
                last = name.rsplit(".", 1)[-1]
                alt = sorted(m for m in mods if m.endswith("." + last))
                missing.append(f"- module {name}  ({', '.join(locs[:3])})"
                               + (f" -> similar: {', '.join(alt[:3])}" if alt else ""))
    elif drv == "nodejs":
        for name, locs in project_imports(project, "nodejs").items():
            if not name.startswith("snowflake-sdk/"):
                continue
            sub = name[len("snowflake-sdk/"):]
            cands = [sub, sub + ".js", sub + ".json", sub + "/index.js", sub + ".cjs"]
            if not any(c in files for c in cands):
                missing.append(f"- {name}  ({', '.join(locs[:3])})")
    return missing


def python_ecosystem_pins(declared, pkg, new):
    out = []
    cands = [d for d in declared if d != pkg][:40]

    def check(dep):
        try:
            info = json.loads(http_get(f"https://pypi.org/pypi/{dep}/json", timeout=15))["info"]
        except Exception:  # noqa: BLE001
            return None
        for r in info.get("requires_dist") or []:
            if _req_name(r) == pkg and "extra" not in r:
                spec = r[len(pkg):]
                m = re.search(r"<\s*=?\s*(\d+)", spec)
                if m and int(m.group(1)) <= (major(new) or 0):
                    return f"- {dep} {info.get('version')} requires {r.strip()} -> blocks {pkg} {new}; " \
                           f"upgrade {dep} to a release that allows it, or stop and tell the user"
                return f"- {dep} {info.get('version')} requires {r.strip()} (compatible?)"
        return None

    with concurrent.futures.ThreadPoolExecutor(8) as ex:
        for r in ex.map(check, cands):
            if r:
                out.append(r)
    return out


# --------------------------------------------------------------------------- scan

STOP = set("""true false null none nil undefined self this string object number integer boolean float double long int
str bytes list dict array map value values type types name names error errors exception exceptions result results row
rows column columns select from where insert into update delete create table alter session set and the new old driver
snowflake connection connections connect cursor statement statements query queries execute close get put file files
data default defaults option options config java python node nodejs odbc jdbc sql http https url json utf8 api sdk core
rust wrapper test tests example foo bar baz main index args kwargs params param callback promise async await function
return returns class method methods field fields property properties key keys text message code codes count size length
time date timestamp variant binary decimal char varchar boolean real numeric bigint smallint tinyint user password
account warehouse database schema role host port token level debug info warn warning trace log logs logger stage
format number_of with without when then else case null_value nan inf the_""".split())

HOTSPOTS = [
    ("connection setup / auth / config", ["auth", "connection", "config"],
     r"\bconnect\s*\(|createConnection|createPool|getConnection\s*\(|DriverManager|DataSource|SQLDriverConnect|"
     r"SQLConnect|SnowflakeDbConnection|sql\.Open|connections\.toml|authenticator|private_?key|proxy|ocsp|"
     r"insecure|login_?timeout|network_?timeout"),
    ("error handling / error codes", ["errors"],
     r"\bexcept\b|catch\s*\(|\.errno\b|sqlstate|sqlState|getErrorCode|getSQLState|SQLGetDiagRec|\berr\.code\b|"
     r"\.code\s*===?|ErrorCode\.|\b[0-9]{6}\b"),
    ("result value types / formatting", ["types", "metadata"],
     r"Decimal|BigDecimal|BigInt|datetime|getTimestamp|getDate\b|getTime\b|getObject|getString|toISOString|"
     r"JSON\.stringify|json\.dumps|strftime|isoformat|fetchAsString|toJSON|SQL_C_|SQLGetData|SQLBindCol|"
     r"tz_?info|timezone|TIMESTAMP_(?:LTZ|NTZ|TZ)|VARIANT|parseFloat|Number\(|round\(|to_pandas|fetch_pandas|"
     r"DictCursor|rowMode|cursor\.description|getColumnType|getMetaData"),
    ("binding / batches / multi-statement", ["query", "types"],
     r"executemany|addBatch|executeBatch|\bbinds\s*:|setObject|setTimestamp|setBigDecimal|SQLBindParameter|"
     r"paramstyle|qmark|pyformat|MULTI_STATEMENT|execute_string|execute_async|executeAsync|getUpdateCount|"
     r"rowcount|getNumUpdatedRows|SQLRowCount|streamRows|fetchmany|setFetchSize|query_?timeout"),
    ("file transfer (PUT/GET)", ["put-get", "file-transfer"],
     r"\bPUT\s+['\"]?file:|\bGET\s+@|file://|uploadStream|downloadStream|FileTransferAgent|uploadFile|"
     r"AUTO_COMPRESS|SOURCE_COMPRESSION|OVERWRITE\s*="),
    ("logging / driver config files / env", ["config", "logging"],
     r"getLogger\(['\"]snowflake|logLevel|log_level|LogLevel|LogPath|tracing|simba\.snowflake|sf\.odbc\.ini|"
     r"odbcinst|SF_[A-Z_]+|SNOWFLAKE_[A-Z_]+_(?:PATH|DIR|CONFIG)|JAVA_TOOL_OPTIONS|add-opens|easy_logging|"
     r"client_config|configure\s*\("),
    ("driver identity / version checks", ["metadata"],
     r"__version__|getDriverVersion|getDriverName|getDriverMajorVersion|SQL_DRIVER_(?:VER|NAME)|"
     r"snowflake-sdk/package\.json|importlib\.metadata"),
    ("session / parameters / async & pooling", ["session", "connection", "query"],
     r"ALTER\s+SESSION|session_parameters|sessionParameters|QUERY_TAG|CLIENT_[A-Z_]+|keep_?alive|"
     r"threading|ThreadPool|ExecutorService|multiprocessing|fork\(|Promise\.all|getResultsFromQueryId|"
     r"get_results_from_sfqid|query_result|isStillRunning|getQueryStatus"),
]

BUILTIN_ROOTS = {"json", "os", "sys", "time", "datetime", "decimal", "math", "re", "logging", "typing", "java",
                 "javax", "JSON", "Math", "Object", "Date", "String", "Number", "console", "process", "Buffer",
                 "Promise", "System", "Array", "Error", "std", "fmt", "Console", "Convert", "Thread"}

KEY_RX = re.compile(r"(?:^|[{,(\s])['\"]?([A-Za-z_]\w*)['\"]?\s*:(?!:)|\b([A-Za-z_]\w*)\s*=(?!=)|"
                    r"(?:put|setProperty|getProperty|get|set)\(\s*['\"]([A-Za-z_][\w.\-]*)['\"]")

IDENT_RX = re.compile(r"[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)*")
CODE_RX = re.compile(r"\b(?:\d{6}|[0-9A-Z]{2}[0-9A-Z]{3})\b")


def token_strength(tok, from_tick):
    if re.fullmatch(r"\d{6}", tok):
        return 2
    if re.fullmatch(r"[0-9A-Z]{5}", tok):
        return 2 if (re.search(r"\d", tok) and re.search(r"[A-Z]", tok) or tok[:2] in ("08", "22", "42", "57", "HY", "0A")) else 0
    if tok.lower() in STOP or len(tok) < 4:
        return 0
    if "." in tok or "_" in tok.strip("_") or re.search(r"[a-z][A-Z]", tok) or re.match(r"[A-Z][a-z]+[A-Z]", tok):
        return 2 if len(tok) >= 6 else 1
    return 1.5 if from_tick and len(tok) >= 5 else 0


def bd_tokens(e):
    """Identifier-like tokens named by a BD. camelCase names only count as strong when the BD title names them;
    standard API method names recur in the body of many unrelated entries."""
    body = bd_tokens_raw(" ".join([e["old"], e["new"], e["description"]]))
    title = bd_tokens_raw(e["name"])
    out = dict(title)
    for t, s in body.items():
        if t in title:
            continue
        camel_only = s >= 2 and "_" not in t and "." not in t and not re.fullmatch(r"[0-9A-Z]{5}|\d{6}", t)
        if camel_only:
            s = 1.5
        elif s == 1.5 and re.fullmatch(r"[a-z]+", t):
            s = 1.4  # plain English word from the body: never a HIT on its own
        out[t] = s
    return out


def bd_tokens_raw(text):
    toks = {}

    def add(t, tick):
        t = t.strip(".").rstrip("()")
        if not t:
            return
        parts = [t] + (t.split(".") if "." in t else [])
        for x in parts:
            s = token_strength(x, tick)
            if s:
                toks[x] = max(toks.get(x, 0), s)

    for span in re.findall(r"`([^`\n]{1,160})`", text):
        for m in IDENT_RX.finditer(span):
            add(m.group(0), True)
        for m in CODE_RX.finditer(span):
            add(m.group(0), True)
    plain = re.sub(r"`[^`\n]*`", " ", text)
    for m in IDENT_RX.finditer(plain):
        t = m.group(0)
        if "_" in t or re.search(r"[a-z][A-Z]", t) or re.match(r"[A-Z][a-z]+[A-Z]", t) or "." in t:
            add(t, False)
    for m in re.finditer(r"\b\d{6}\b", plain):
        add(m.group(0), False)
    for m in re.finditer(r"(?i)sql\s*state\s*`?([0-9A-Z]{5})", text):
        add(m.group(1), True)
    return toks


def cmd_scan(args, quiet=False):
    out = work_dir(args)
    bdfile = out / "bds.json"
    entries = []
    if bdfile.exists():
        entries = [e for e in json.loads(bdfile.read_text())["entries"]
                   if e["effective"] == "real" or (e["effective"] == "check" and not args.real_only)]
    else:
        log(f"[warn] {bdfile} missing (run fetch first); only hotspots will be listed")
    tok_bds = {}
    for e in entries:
        for t, s in bd_tokens(e).items():
            tok_bds.setdefault(t, {})[e["id"]] = s
    n = max(1, len(entries))
    df_cap = max(6, int(0.08 * n))
    prefixes = {".".join(t.split(".")[:k]) for t in tok_bds if "." in t for k in range(1, t.count(".") + 1)}
    exact, lower = {}, {}
    for t, m in tok_bds.items():
        weak = len(m) > df_cap or t in prefixes or t.split(".")[0] in BUILTIN_ROOTS
        rec = {bid: (1 if weak else s) for bid, s in m.items()}
        if "_" in t or t.isupper() or re.fullmatch(r"[0-9A-Z]{5}|\d{6}", t):
            lower.setdefault(t.lower(), {}).update(rec)
        else:
            exact.setdefault(t, {}).update(rec)
    hits = {}
    keys_locs = {}
    hot = {h[0]: [] for h in HOTSPOTS}
    hot_rx = [(h[0], re.compile(h[2])) for h in HOTSPOTS]
    by_file = {}
    root = Path(args.project)
    for p in iter_files(root, out):
        rp = rel(p, root)
        if rp.endswith(("MIGRATION_REPORT.md",)):
            continue
        for i, line in enumerate(read_text(p).splitlines(), 1):
            if len(line) > 2000:
                continue
            seen = set()
            for m in IDENT_RX.finditer(line):
                t = m.group(0)
                cands = [t] + t.split(".") + [".".join(t.split(".")[k:]) for k in range(1, t.count(".") + 1)]
                for c in cands:
                    for bid, s in (exact.get(c) or {}).items():
                        seen.add((bid, c, s))
                    for bid, s in (lower.get(c.lower()) or {}).items():
                        seen.add((bid, c, s))
            for m in CODE_RX.finditer(line):
                for bid, s in (lower.get(m.group(0).lower()) or {}).items():
                    seen.add((bid, m.group(0), s))
            for bid, tok, s in seen:
                if s == 1.5 and not (re.fullmatch(r"[a-z]+", tok) and Path(rp).name in MANIFESTS) and re.search(r"(?:['\"]%s['\"]|\b%s\s*['\"]?\s*[:=](?![:=]))" % (re.escape(tok), re.escape(tok)), line):
                    s = 2
                h = hits.setdefault(bid, {"strong": set(), "weak": set(), "locs": []})
                h["strong" if s >= 2 else "weak"].add(tok)
                if len(h["locs"]) < 200:
                    h["locs"].append((rp, i, line.strip(), tok))
            for m in KEY_RX.finditer(line):
                k = next(g for g in m.groups() if g)
                if len(k) >= 4 and k.lower() not in STOP and not (Path(rp).name in MANIFESTS and k.islower()) \
                        and len(keys_locs.setdefault(k, [])) < 50:
                    keys_locs[k].append((rp, i, line.strip()))
            for cat, rx in hot_rx:
                if rx.search(line):
                    hot[cat].append(f"{rp}:{i}")
    texts = {e["id"]: (e["name"], " ".join([e["old"], e["new"], e["description"]])) for e in entries}
    for k, locs in keys_locs.items():
        if k in exact or k.lower() in lower:
            continue
        rx = re.compile(r"(?<![\w.])%s(?![\w])" % re.escape(k), 0 if re.search(r"[a-z][A-Z]", k) else re.I)
        matched = {bid: (2 if rx.search(nm) else 1) for bid, (nm, body) in texts.items()
                   if rx.search(nm) or rx.search(body)}
        if not matched or len(matched) > df_cap:
            continue
        for bid, s in matched.items():
            h = hits.setdefault(bid, {"strong": set(), "weak": set(), "locs": []})
            h["strong" if s >= 2 else "weak"].add(k)
            for rp, i, txt in locs[:20]:
                h["locs"].append((rp, i, txt, k))
    emap = {e["id"]: e for e in entries}
    direct = [b for b, h in hits.items() if h["strong"] and emap[b]["effective"] == "real"]
    direct_check = [b for b, h in hits.items() if h["strong"] and emap[b]["effective"] == "check"]
    possible = [b for b, h in hits.items()
                if not h["strong"] and len(h["weak"]) >= 2 and emap[b]["effective"] == "real"]
    key = lambda b: (IMPACT_RANK.get(emap[b]["impact"], 3), not emap[b]["breaking"], b)
    nreal = sum(1 for e in entries if e["effective"] == "real")
    L = [f"# Scan of {root.resolve().name}: {nreal} real differences + {len(entries) - nreal} to verify",
         "Token hits are leads, not verdicts: open the BD (`ud_migrate.py show <id>`) and the code, then decide.",
         "Absence of a hit does NOT clear a BD: contextual differences (same API, different value) rarely name "
         "an identifier your code uses. Review the hotspots below against bd_index.md.", ""]
    sections = [(f"Direct hits ({len(direct)} BDs, status allowed/todo; a specific identifier/param/code from "
                 "the BD appears in the code)", direct),
                (f"Direct hits on entries to verify ({len(direct_check)}; status fixed-but-text-differs or "
                 "unknown/unreviewed: real only if NEW differs from what YOUR old driver did)", direct_check)]
    for title, group in sections:
        L.append(f"\n## {title}")
        for b in sorted(group, key=key):
            render_hit(L, b, emap[b], hits[b])
    L.append(f"\n## Possible hits ({len(possible)} BDs; only generic words matched - skim the names, open if plausible)")
    for b in sorted(possible, key=key):
        e, h = emap[b], hits[b]
        locs = sorted({f"{rp}:{i}" for rp, i, _, _ in h["locs"]})
        L.append(f"- {b} [{e['impact']}] {e['name']} | words: {', '.join(sorted(h['weak']))} | at {', '.join(locs[:4])}")
    L.append("\n## Review hotspots (generic code patterns where behavior changes usually surface)")
    cats_present = {e["category"] for e in entries}
    for name, bdcats, _ in HOTSPOTS:
        locs = hot[name]
        if not locs:
            continue
        files = sorted({x.rsplit(":", 1)[0] for x in locs})
        rel_cats = [c for c in bdcats if c in cats_present]
        nbd = sum(1 for e in entries if e["category"] in rel_cats and e["effective"] == "real")
        L.append(f"- {name}: {len(locs)} lines in {len(files)} files: {', '.join(locs[:10])}"
                 + (" ..." if len(locs) > 10 else "")
                 + (f"\n  -> read ALL BDs in categories {rel_cats} ({nbd} entries) in bd_index.md and decide per entry"
                    if rel_cats else ""))
    for b in direct + direct_check:
        for rp, i, _, tok in hits[b]["locs"]:
            if tok in hits[b]["strong"]:
                by_file.setdefault(rp, set()).add(b)
    L.append("\n## Direct-hit BDs by file")
    for f in sorted(by_file):
        L.append(f"- {f}: {', '.join(sorted(by_file[f]))}")
    (out / "scan.md").write_text("\n".join(L) + "\n", encoding="utf-8")
    if not quiet:
        print("\n".join(L))
    args._scan = {"hits": hits, "direct": direct, "direct_check": direct_check, "possible": possible,
                  "hot": hot, "entries": entries}
    return direct + direct_check, possible


def render_hit(L, b, e, h):
    L.append(f"\n### {b} [{e['impact']}{', breaking' if e['breaking'] else ''}, {e['status']}] {e['name']}")
    L.append("matched: " + ", ".join(sorted(h["strong"]))
             + (f" (+weak: {', '.join(sorted(h['weak']))})" if h["weak"] else ""))
    strong_locs = []
    for rp, i, txt, tok in h["locs"]:
        if tok in h["strong"] and (rp, i, txt) not in strong_locs:
            strong_locs.append((rp, i, txt))
    for rp, i, txt in strong_locs[:6]:
        L.append(f"  {rp}:{i}: {one_line(txt, 150)}")
    if len(strong_locs) > 6:
        L.append(f"  (+{len(strong_locs) - 6} more)")


# --------------------------------------------------------------------------- show / doc / all

def cmd_show(args):
    out = work_dir(args)
    data = json.loads((out / "bds.json").read_text())
    emap = {e["id"]: e for e in data["entries"]}
    caps = {"old": 900, "new": 900, "description": 500}
    if data["entries"]:
        print(f"(source: {re.sub(r'/[^/]+$', '/', data['entries'][0]['url'])}...)")
    for want in args.ids:
        e = emap.get(want) or emap.get("BD#" + want.lstrip("#")) or \
            next((x for x in data["entries"] if x["id"].endswith("/" + want) or x["id"].endswith(want)), None)
        if not e:
            print(f"### {want}: not found")
            continue
        print(f"### {e['id']} [{e['status']}, {e['impact']}{', breaking' if e['breaking'] else ''}] {e['name']}")
        for k in ("old", "new", "description"):
            if e[k]:
                t = one_line(e[k])
                if not args.full and len(t) > caps[k]:
                    t = t[:caps[k]] + f" ...(+{len(t) - caps[k]} chars: show --full {e['id']})"
                print(f"{'NOTE' if k == 'description' else k.upper()}: {t}")
        if args.rationale and e["rationale"]:
            print(f"RATIONALE: {one_line(e['rationale'])}")
        if args.full:
            print(f"URL: {e['url']}")
        print()


def cmd_doc(args):
    out = work_dir(args)
    dest, heads = fetch_doc(args.url, out)
    print(f"[written] {dest} ({dest.stat().st_size} B)")
    print("\n".join(heads))


FEATURES = [
    # (label, regex on the BD title, regex on the project's code). A BD whose title is about a feature the code
    # never mentions is collapsed in BRIEF.md (high impact and scan hits never are; `index --all` shows everything).
    ("OAuth", r"(?i)oauth", r"(?i)oauth"),
    ("browser SSO / SAML", r"(?i)externalbrowser|external.browser|\bbrowser\b|\bSSO\b|saml",
     r"(?i)externalbrowser|saml|\bsso\b|browser"),
    ("Okta", r"(?i)\bokta\b", r"(?i)okta"),
    ("MFA / passcode", r"(?i)\bmfa\b|passcode|\btotp\b|\bduo\b", r"(?i)mfa|passcode|totp"),
    ("programmatic access token", r"\bPAT\b|(?i:programmatic.access)", r"\bPAT\b|(?i:programmatic.?access)"),
    ("workload identity", r"(?i)workload.identity|\bWIF\b", r"(?i)workload.?identity|\bWIF\b"),
    ("pandas / DataFrame", r"(?i)pandas|dataframe", r"(?i)pandas|dataframe"),
    ("iODBC", r"(?i)iodbc", r"(?i)iodbc"),
    ("Windows-only", r"\bWindows\b", r"(?i)windows|win32|win64|\.dll\b|\.msi\b|\.bat\b|\.ps1\b|HKEY|registry"),
    ("macOS-only", r"\bmacOS\b|\bKeychain\b", r"(?i)macos|darwin|\.dylib\b|\bosx\b|keychain"),
]
FILE_XFER_CATS = ("put-get", "file-transfer")
FILE_XFER_CODE = (r"""(?i)['"`]\s*(?:PUT|GET)\s+['"]?(?:file:|@|\{|\$|%|'|")|file://|upload_?stream|download_?stream|"""
                  r"upload_?file|download_?file|FileTransfer|\bput_get\b")


def host_platform_dirs():
    import platform
    m, sysname = platform.machine().lower(), platform.system()
    arm = m in ("aarch64", "arm64")
    if sysname == "Darwin":
        return {"macaarch64" if arm else "mac64"}
    if sysname == "Windows":
        return {"win64"}
    return {"linuxaarch64" if arm else "linux"}


def compact_deps(lines):
    """Merge '## heading' + 'none' lines; keep only this host's ODBC platform listing."""
    res, i, plat, others = [], 0, host_platform_dirs(), []
    lines = [y for x in lines for y in str(x).split("\n") if y.strip()]
    while i < len(lines):
        x = lines[i]
        m = re.match(r"(\w+)/[\d.]+: ", x)
        if m and m.group(1) in ("linux", "linuxaarch64", "macaarch64", "mac64", "win64"):
            if m.group(1) in plat:
                res.append(x + "  (this host)")
            else:
                others.append(m.group(1))
            i += 1
            continue
        if x.startswith("## ") and i + 1 < len(lines) and lines[i + 1].startswith("none"):
            res.append(x[3:].rstrip(":") + ": " + lines[i + 1])
            i += 2
            continue
        res.append(x[3:] if x.startswith("## ") else x)
        i += 1
    if others:
        res.append("other platforms on sfc-repo: " + ", ".join(others))
    return res


def code_corpus(project, out):
    parts = []
    for p in iter_files(project, out):
        if p.name != "MIGRATION_REPORT.md":
            parts.append(read_text(p))
    return "\n".join(parts)


def inventory(project, out, limit=80):
    rows = []
    for p in iter_files(project, out):
        if p.name == "MIGRATION_REPORT.md":
            continue
        rows.append(f"{rel(p, project)} ({len(read_text(p).splitlines())})")
    rows.sort()
    more = f" ... +{len(rows) - limit} more" if len(rows) > limit else ""
    return ", ".join(rows[:limit]) + more


def write_brief(args, out, drv, d, rep, deps):
    """BRIEF.md: the one file the agent reads. Index of real differences with scan hits inline, entries for
    features the code never uses collapsed, hotspots, dependency findings and project inventory."""
    sc = getattr(args, "_scan", None) or {}
    entries = sc.get("entries") or []
    hits = sc.get("hits", {})
    direct = set(sc.get("direct", [])) | set(sc.get("direct_check", []))
    possible = set(sc.get("possible", []))
    corpus = code_corpus(args.project, out)
    used = {lab: bool(re.search(crx, corpus)) for lab, _, crx in FEATURES}
    used["file transfer (PUT/GET)"] = bool(re.search(FILE_XFER_CODE, corpus))
    cfg = DRIVERS[drv]
    new = args.new_version
    B = [f"# UD migration brief: {cfg['title']} {d.get('old_version')} -> {new}",
         f"Work dir W={out}  (later commands find it automatically; or pass --out W)",
         f"New package: {cfg['new_pkg']}",
         "Driver referenced at (dependency switch / config): " + "; ".join(d.get("evidence", [])[:8])]
    if rep.get("ref"):
        B.append(f"BD catalog: https://github.com/{REPO}/tree/{rep['ref']}/{cfg['bd']} ({rep.get('ref_reason')}); "
                 f"counts {rep.get('bd_counts')}")
    om = d.get("old_major")
    if om and cfg.get("new_major") and om < cfg["new_major"] - 1:
        B.append(f"OLD LINE: project is on {om}.x; the BDs compare with the latest {cfg['new_major'] - 1}.x. Also check "
                 f"breaking changes between them: {cfg.get('old_changelog') or 'old-driver release notes'}"
                 + (" (the 3.x->4.x guide was fetched too)" if om == 3 and cfg.get("guides_old_major_3") else ""))
    for nnote in rep.get("notes", []):
        B.append(f"NOTE: {nnote}")
    gl = rep.get("guides", [])
    if gl:
        B.append("Guides (grep for names, do not read whole): " + "; ".join(
            f"{Path(g['file']).name} ({g['bytes'] // 1000} KB)" for g in gl))
        heads = [h for h in gl[0].get("headings", []) if re.match(r"\s*L\d+: #{1,2} ", h)][:25]
        if heads:
            B.append(f"Primary guide sections ({Path(gl[0]['file']).name}; read one with `read FILE:A-B`): "
                     + " | ".join(h.strip() for h in heads))
    other = [x for x in ("changelog", "troubleshooting") if rep.get(x)]
    if other:
        B.append("Also in W (`grep` only): changelog-new.md, troubleshooting.md, bd_details.md, bd_unknown.md, "
                 "guide-*.md")
    B += ["", "## Environment"] + env_lines(out, args.project)
    B += ["", "## Dependencies (deps.md)"] + compact_deps(deps[1:60])[:40]
    B += ["", f"## Project files (lines): {inventory(args.project, out)}"]

    real = sorted([e for e in entries if e["effective"] == "real"], key=sort_key)
    fixed_check = sorted([e for e in entries if e["effective"] == "check" and e["status"] == "fixed"], key=sort_key)
    unknown_hit = sorted([e for e in entries if e["effective"] == "check" and e["status"] != "fixed"
                          and e["id"] in direct], key=sort_key)
    collapsed = {}

    def gate(e):
        if e["impact"] == "high":
            return None
        for lab, nrx, _ in FEATURES:
            if not used[lab] and re.search(nrx, e["name"]):
                return lab
        if e["category"] in FILE_XFER_CATS and not used["file transfer (PUT/GET)"]:
            return "file transfer (PUT/GET)"
        return None

    def line(e):
        imp = (e["impact"] or "?")[0] + ("B" if e["breaking"] else "")
        st = "" if e["status"] == "allowed" else f" [{e['status'].upper()}]"
        txt = f"- {e['id']} | {imp} | {one_line(e['name'], 110)}{st}"
        h = hits.get(e["id"])
        if e["id"] in direct and h:
            locs = []
            for rp, i, _, tok in h["locs"]:
                if tok in h["strong"] and f"{rp}:{i}" not in locs:
                    locs.append(f"{rp}:{i}")
            txt += f"  <= HIT {','.join(sorted(h['strong']))[:50]} @ {locs[0] if locs else '?'}" + \
                   (f" +{len(locs) - 1}" if len(locs) > 1 else "")
        return txt

    def section(title, group, allow_gate=True):
        out_l, cat = [], None
        shown = []
        for e in group:
            lab = gate(e) if allow_gate else None
            if lab:
                collapsed.setdefault(lab, []).append(e["id"])
            else:
                shown.append(e)
        for e in shown:
            if e["category"] != cat:
                cat = e["category"]
                out_l.append(f"### {title}{cat} ({sum(1 for x in shown if x['category'] == cat)})")
            out_l.append(line(e))
        return out_l

    B += ["", f"## Behavior differences: {len(real)} real (allowed/todo) + {len(fixed_check)} 'fixed' whose text "
              "still differs from the old driver",
          "Line: id | impact h/m/l + B=breaking | title | `<= HIT tokens @ file:line` = identifier from the BD found "
          "in the code (a lead, not a verdict). No HIT does not clear an entry: contextual differences (same API, "
          "different value/format/error) rarely name your identifiers. Details: `ud_migrate.py show ID [ID...]`."]
    B += section("", real)
    if fixed_check:
        B += ["", "## FIXED but text still differs (the 'fix' can be spec compliance that differs from your old "
                  "driver; check the ones in areas your code uses)"]
        B += section("fixed: ", fixed_check)
    if unknown_hit:
        B += ["", "## Unreviewed (status unknown) entries with a HIT (real only if NEW differs from your old driver)"]
        B += section("unknown: ", unknown_hit, allow_gate=False)
    if collapsed:
        B += ["", "## Collapsed: title is about a feature this code never mentions (`ud_migrate.py index --all` "
                  "lists them; expand one if the app uses the feature indirectly, e.g. via config or env)"]
        for lab, ids in collapsed.items():
            B.append(f"- {lab}: {len(ids)} entries")
    hot = sc.get("hot", {})
    if hot:
        B += ["", "## Review hotspots (code lines where contextual differences usually surface -> BD categories)"]
        cats_present = {e["category"] for e in entries}
        for name, bdcats, _ in HOTSPOTS:
            locs = hot.get(name) or []
            if not locs:
                continue
            rel_cats = [c for c in bdcats if c in cats_present]
            B.append(f"- {name} {rel_cats}: {len(locs)} lines: {', '.join(locs[:8])}" + (" ..." if len(locs) > 8 else ""))
    (out / "BRIEF.md").write_text("\n".join(B) + "\n", encoding="utf-8")
    return B


def cmd_all(args):
    out = work_dir(args)
    args.out = str(out)
    found = cmd_detect(args, quiet=True)
    drivers = [k for k in found if k in DRIVERS]
    if not drivers:
        msg = (f"W={out}\nNo Snowflake driver detected. Pass --driver and check dependency files manually.")
        (out / "BRIEF.md").write_text(msg + "\n", encoding="utf-8")
        print(msg)
        return
    drv = args.driver or drivers[0]
    args.driver = drv
    d = found.get(drv, {})
    rep = cmd_fetch(args, detected=found, quiet=True)
    args.old_version = d.get("old_version")
    args.new_version = args.new_version or d.get("new_version_latest")
    deps = cmd_deps(args, detected=found, quiet=True)
    cmd_scan(args, quiet=True)
    B = write_brief(args, out, drv, d, rep, deps)
    if len(drivers) > 1 and not args.driver_given:
        B.insert(1, f"SEVERAL drivers detected: {drivers}. This brief covers {drv}; rerun `all --driver X` for others.")
        (out / "BRIEF.md").write_text("\n".join(B) + "\n", encoding="utf-8")
    text = "\n".join(B)
    if len(text) > 28000:
        text = text[:28000] + f"\n... (truncated; the rest is in {out}/BRIEF.md: read it from line " \
               f"{text[:28000].count(chr(10)) + 1})"
    print(text)


def cmd_index(args):
    out = work_dir(args)
    if args.all:
        print(read_text(out / "bd_index.md"))
    else:
        print(read_text(out / "BRIEF.md"))


# --------------------------------------------------------------------------- env

ENV_DIR, JUNIT_DIR = ".ud-env", ".ud-junit"
PY_TOOL_FILES = ("pyproject.toml", "setup.cfg", "setup.py", "tox.ini", "Pipfile", "hatch.toml", "noxfile.py")


def split_cmd(cmd):
    """Split a command line without a shell: POSIX quoting; on Windows a backslash is a path character."""
    lex = shlex.shlex(cmd, posix=True)
    lex.whitespace_split = True
    lex.commenters = ""
    if os.name == "nt":
        lex.escape = ""
    return list(lex)


def _wrapper(root, name):
    """The project's build wrapper (`mvnw`, `gradlew`) in the form this OS runs, or None."""
    if os.name == "nt":
        for ext in (".cmd", ".bat"):
            if (root / (name + ext)).is_file():
                return f".\\{name}{ext}"
        return None
    return f"./{name}" if (root / name).is_file() else None


def _cand(tool, evidence, test=None, setup=None, build=None, env=None, notes=None):
    return {"tool": tool, "evidence": evidence, "setup": setup or [], "build": build, "test": test, "run": None,
            "env": env or {}, "notes": notes or []}


def _python_envs(root, files):
    text = {n: read_text(root / n) for n in PY_TOOL_FILES if (root / n).is_file()}
    reqs = sorted(p.name for p in root.glob("*requirements*.txt"))
    for r in reqs:
        text[r] = read_text(root / r)
    if not text:
        return []
    py = text.get("pyproject.toml", "")
    alltxt = "\n".join(text.values())
    names = {Path(f).name for f in files}
    if re.search(r"\bpytest\b", alltxt) or names & {"conftest.py", "pytest.ini"}:
        runner = "pytest"
    elif any(re.search(r"(^|/)test_\w*\.py$|_test\.py$", f) for f in files):
        runner = "unittest"
    else:
        runner = None
    mod = {"pytest": "pytest", "unittest": "unittest discover"}.get(runner)
    env = {"PYTEST_ADDOPTS": "{env:PYTEST_ADDOPTS} --junitxml={junit}/pytest.xml"} if runner == "pytest" else {}
    notes = [] if runner else ["no tests found: ask the user for a test or run command"]
    out = []
    hatch = py if "[tool.hatch" in py else text.get("hatch.toml", "")
    if hatch:
        script = None
        for m in re.finditer(r"^\[(?:tool\.hatch\.)?envs\.([\w-]+)\.scripts\][ \t]*$((?:\n(?!\[).*)*)", hatch, re.M):
            s = re.search(r'^\s*"?(test|tests|unit|unit-tests?|test-unit)"?\s*=', m.group(2), re.M)
            if s:
                script = s.group(1) if m.group(1) == "default" else f"{m.group(1)}:{s.group(1)}"
                break
        out.append(_cand("hatch", "pyproject.toml [tool.hatch]" if "[tool.hatch" in py else "hatch.toml",
                         f"hatch run {script}" if script else ("hatch test" if runner else None),
                         env=dict(env, HATCH_DATA_DIR="{proj}/" + ENV_DIR + "/hatch"), notes=notes))
    if "[tool.poetry" in py:
        out.append(_cand("poetry", "pyproject.toml [tool.poetry]", f"poetry run python -m {mod}" if mod else None,
                         setup=["poetry install"], env=dict(env, POETRY_VIRTUALENVS_IN_PROJECT="true"), notes=notes))
    if (root / "uv.lock").is_file() or "[tool.uv" in py:
        out.append(_cand("uv", "uv.lock" if (root / "uv.lock").is_file() else "pyproject.toml [tool.uv]",
                         f"uv run python -m {mod}" if mod else None, env=env, notes=notes))
    if "Pipfile" in text:
        out.append(_cand("pipenv", "Pipfile", f"pipenv run python -m {mod}" if mod else None,
                         setup=["pipenv install --dev"], env=dict(env, PIPENV_VENV_IN_PROJECT="1"), notes=notes))
    if "tox.ini" in text or "[tool.tox" in py:
        out.append(_cand("tox", "tox.ini" if "tox.ini" in text else "pyproject.toml [tool.tox]", "tox",
                         notes=["tox passes only the variables in its pass_env to tests"]))
    if "noxfile.py" in text:
        out.append(_cand("nox", "noxfile.py", "nox"))
    if reqs or "setup.py" in text or "[project]" in py:
        setup = ["{python} -m venv .venv"]
        setup += [f"{{venv_python}} -m pip install -r {r}" for r in reqs]
        if not reqs:
            setup.append("{venv_python} -m pip install .")
        if runner == "pytest" and not re.search(r"(?im)^\s*pytest\b", "\n".join(text.get(r, "") for r in reqs)):
            setup.append("{venv_python} -m pip install pytest")
        out.append(_cand("pip + venv", ", ".join(reqs) or ("setup.py" if "setup.py" in text else "pyproject.toml"),
                         f"{{venv_python}} -m {mod}" if mod else None, setup=setup, env=env, notes=notes))
    return out


def _node_envs(root, files):
    pj = root / "package.json"
    if not pj.is_file():
        return []
    try:
        scripts = json.loads(read_text(pj)).get("scripts") or {}
    except ValueError:
        scripts = {}
    if (root / "pnpm-lock.yaml").is_file():
        pm, setup = "pnpm", "pnpm install --frozen-lockfile"
    elif (root / "yarn.lock").is_file():
        pm, setup = "yarn", "yarn install --frozen-lockfile"
    else:
        pm, setup = "npm", "npm ci" if (root / "package-lock.json").is_file() else "npm install"
    test = scripts.get("test")
    has_test = bool(test) and "no test specified" not in test
    notes = [f"`{pm} test` runs: {one_line(test, 120)}"] if has_test else \
        ["no test script: ask the user for a test or run command"]
    if "start" in scripts:
        notes.append(f"`{pm} start` runs: {one_line(scripts['start'], 120)}")
    return [_cand(pm, "package.json" + (f" + {pm} lockfile" if pm != "npm" else ""), f"{pm} test" if has_test else None,
                  setup=[setup], build=f"{pm} run build" if "build" in scripts else None, notes=notes)]


def _jvm_envs(root, files):
    out = []
    tests = any(f.replace(os.sep, "/").startswith("src/test/") or "/src/test/" in f.replace(os.sep, "/")
                for f in files)
    note = [] if tests else ["no src/test: ask the user for a test or run command"]
    if (root / "pom.xml").is_file():
        mvn = _wrapper(root, "mvnw") or "mvn"
        out.append(_cand("maven", "pom.xml" + (" + mvnw" if mvn != "mvn" else ""), f"{mvn} -B test" if tests else None,
                         build=None if tests else f"{mvn} -B -DskipTests package", notes=note))
    if any((root / n).is_file() for n in ("build.gradle", "build.gradle.kts")):
        g = _wrapper(root, "gradlew") or "gradle"
        out.append(_cand("gradle", "build.gradle" + (" + gradlew" if g != "gradle" else ""),
                         f"{g} --console=plain test" if tests else None,
                         build=None if tests else f"{g} --console=plain assemble", notes=note))
    if (root / "build.sbt").is_file():
        out.append(_cand("sbt", "build.sbt", "sbt test" if tests else None, build=None if tests else "sbt compile",
                         notes=note))
    return out


def _other_envs(root, files):
    out = []
    projs = [f for f in files if f.endswith((".csproj", ".fsproj", ".vbproj"))]
    if projs or list(root.glob("*.sln")):
        test = any("Microsoft.NET.Test.Sdk" in read_text(root / f) for f in projs)
        out.append(_cand("dotnet", ", ".join(projs[:3]) or "*.sln", "dotnet test --logger trx" if test else None,
                         build=None if test else "dotnet build",
                         notes=[] if test else ["no test project: ask the user for a test or run command"]))
    if (root / "go.mod").is_file():
        test = any(f.endswith("_test.go") for f in files)
        out.append(_cand("go", "go.mod", "go test -v ./..." if test else None, build=None if test else "go build ./...",
                         notes=[] if test else ["no _test.go files: ask the user for a test or run command"]))
    if (root / "CMakeLists.txt").is_file():
        cm = "\n".join(read_text(root / f) for f in files if Path(f).name == "CMakeLists.txt")
        test = bool(re.search(r"\b(enable_testing|add_test|gtest_discover_tests)\s*\(", cm))
        out.append(_cand("cmake", "CMakeLists.txt",
                         "ctest --test-dir build --output-on-failure --output-junit ud-junit.xml" if test else None,
                         setup=["cmake -S . -B build"], build="cmake --build build",
                         notes=[] if test else ["no CTest tests: ask the user for a test or run command"]))
    elif (root / "Makefile").is_file():
        test = bool(re.search(r"^test\s*:", read_text(root / "Makefile"), re.M))
        out.append(_cand("make", "Makefile", "make test" if test else None, build="make",
                         notes=[] if test else ["no `test` target: ask the user for a test or run command"]))
    return out


def detect_env(project):
    """Build/test tool candidates for the project, most specific first. Each names the commands that set the
    project up, build it and run its tests in a clean copy, and the environment variables they need."""
    root = Path(project).resolve()
    files = [rel(p, root).replace(os.sep, "/") for p in iter_files(root)]
    out = []
    for fn in (_python_envs, _jvm_envs, _node_envs, _other_envs):
        out += fn(root, files)
    return out


def _render_env(c):
    parts = [f"setup: {', then '.join(c['setup'])}" if c["setup"] else None, f"build: {c['build']}" if c["build"] else None,
             f"test: {c['test']}" if c["test"] else "test: NONE", f"run: {c['run']}" if c.get("run") else None]
    rows = ["   " + "; ".join(x for x in parts if x)]
    if c["env"]:
        rows.append("   env: " + ", ".join(f"{k}={v}" for k, v in c["env"].items()))
    rows += [f"   note: {n}" for n in c.get("notes", [])]
    return rows


def env_lines(out, project):
    """BRIEF/`env` text: the confirmed environment, else the candidates to confirm."""
    envf = out / "env.json"
    if envf.is_file():
        c = json.loads(read_text(envf))
        return [f"Environment (confirmed): {c['tool']}"] + _render_env(c)
    cands = detect_env(project)
    if not cands:
        return ["Environment: no build/test tool detected. Ask the user how the project is set up, built and tested "
                "(or run), then record it: `env PROJECT --test CMD [--setup CMD ...] [--build CMD] [--run CMD]`."]
    L = ["Environment candidates (NOT confirmed). Ask the user to confirm or correct, then record the answer with "
         "`env PROJECT --use N` (corrections: --setup CMD ... / --build / --test / --run CMD, --set KEY=VALUE; "
         "an empty value drops a step):"]
    for i, c in enumerate(cands, 1):
        L.append(f"{i}. {c['tool']}  ({c['evidence']})")
        L += _render_env(c)
    return L


def cmd_env(args):
    choosing = bool(args.use or args.setup is not None or args.build is not None or args.test is not None
                    or args.run is not None or args.set)
    out = work_dir(args, fresh=not choosing and not args.out)
    cf = out / "env_candidates.json"
    if not choosing:
        cands = detect_env(args.project)
        cf.write_text(json.dumps(cands, indent=1), encoding="utf-8")
        print(f"W={out}")
        print("\n".join(env_lines(out, args.project)))
        return
    cands = json.loads(read_text(cf)) if cf.is_file() else detect_env(args.project)
    if args.use and not 1 <= args.use <= len(cands):
        sys.exit(f"--use {args.use}: there are {len(cands)} candidates")
    c = dict(cands[args.use - 1]) if args.use else _cand("custom", "given by the user")
    if args.setup is not None:
        c["setup"] = [s for s in args.setup if s.strip()]
    for k in ("build", "test", "run"):
        v = getattr(args, k)
        if v is not None:
            c[k] = v.strip() or None
    for kv in args.set or []:
        k, _, v = kv.partition("=")
        if v:
            c["env"][k] = v
        else:
            c["env"].pop(k, None)
    if not c["test"] and not c["run"]:
        sys.exit("No test or run command: ask the user how the project is tested or run, then pass --test or --run")
    c["notes"] = []
    (out / "env.json").write_text(json.dumps(c, indent=1), encoding="utf-8")
    print(f"W={out}\nEnvironment recorded ({out / 'env.json'}): {c['tool']}")
    print("\n".join(_render_env(c)))


def env_steps(c):
    steps = [{"name": f"setup{i}", "kind": "setup", "cmd": s} for i, s in enumerate(c.get("setup") or [], 1)]
    return steps + [{"name": k, "kind": k, "cmd": c[k]} for k in ("build", "test", "run") if c.get(k)]


def _expand(s, proj):
    vp = proj / ".venv" / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
    s = (s.replace("{python}", sys.executable).replace("{venv_python}", str(vp))
         .replace("{proj}", str(proj)).replace("{junit}", str(proj / JUNIT_DIR)))
    return re.sub(r"\{env:(\w+)\}", lambda m: os.environ.get(m.group(1), ""), s).strip()


def _resolve_exe(name, proj):
    """A bare name is looked up on PATH (with PATHEXT on Windows); a path is relative to the project copy."""
    if os.path.isabs(name):
        return shutil.which(name) or (name if Path(name).is_file() else None)
    if "/" in name or "\\" in name:
        p = proj / name
        return shutil.which(str(p)) or (str(p) if p.is_file() else None)
    return shutil.which(name)


def _run_step(step, proj, env, base, timeout):
    argv = [_expand(a, proj) for a in split_cmd(step["cmd"])]
    exe = _resolve_exe(argv[0], proj) if argv else None
    t0 = time.time()
    with open(base / f"{step['name']}.stdout.txt", "wb") as so, open(base / f"{step['name']}.stderr.txt", "wb") as se:
        if not exe:
            se.write(f"command not found: {argv[0] if argv else '(empty)'}\n".encode())
            rc = "not found"
        else:
            try:
                rc = subprocess.run([exe] + argv[1:], cwd=proj, stdout=so, stderr=se, stdin=subprocess.DEVNULL,
                                    env=env, timeout=timeout).returncode
            except subprocess.TimeoutExpired:
                rc = "timeout"
            except OSError as e:
                se.write(f"{e}\n".encode())
                rc = "error"
    return dict(step, exit=rc, seconds=round(time.time() - t0, 1))


REPORT_PRUNE = {".git", "node_modules", ENV_DIR, "site-packages", ".gradle", ".m2", "__pycache__", ".tox", ".nox"}


def test_report_files(proj, since):
    """JUnit XML and TRX files written by this run."""
    found = []
    for dp, dns, fns in os.walk(proj):
        dns[:] = [d for d in dns if d not in REPORT_PRUNE and not d.startswith(".venv")]
        for fn in fns:
            if not fn.endswith((".xml", ".trx")):
                continue
            p = Path(dp) / fn
            try:
                if p.stat().st_mtime < since - 1:
                    continue
                with open(p, "rb") as fh:
                    head = fh.read(4096)
            except OSError:
                continue
            if b"<testsuite" in head or b"<TestRun" in head:
                found.append(p)
    return found


def parse_test_results(files, base, steps):
    """test id -> passed / failed / skipped, from JUnit XML, TRX or `go test -v` output; None if none found."""
    res = {}

    def put(tid, st):
        if res.get(tid) != "failed":
            res[tid] = st
    for f in files:
        try:
            root = ET.parse(f).getroot()
        except (ET.ParseError, OSError):
            continue
        for el in root.iter():
            tag = el.tag.rsplit("}", 1)[-1]
            if tag == "testcase":
                kids = {c.tag.rsplit("}", 1)[-1] for c in el}
                cls = el.get("classname") or el.get("file") or ""
                put(f"{cls}::{el.get('name', '?')}" if cls else el.get("name", "?"),
                    "failed" if kids & {"failure", "error"} else "skipped" if "skipped" in kids else "passed")
            elif tag == "UnitTestResult":
                o = (el.get("outcome") or "").lower()
                put(el.get("testName", "?"),
                    "passed" if o == "passed" else "skipped" if o in ("notexecuted", "inconclusive") else "failed")
    if not res:
        for st in steps:
            if st["kind"] == "test":
                for m in re.finditer(r"^\s*--- (PASS|FAIL|SKIP): (\S+)", read_text(base / f"{st['name']}.stdout.txt"),
                                     re.M):
                    put(m.group(2), {"PASS": "passed", "FAIL": "failed", "SKIP": "skipped"}[m.group(1)])
    return res or None


def _test_summary(tests):
    if tests is None:
        return "no per-test results (exit code compared)"
    n = {s: sum(1 for v in tests.values() if v == s) for s in ("passed", "failed", "skipped")}
    return f"{len(tests)} tests ({n['passed']} passed, {n['failed']} failed, {n['skipped']} skipped)"


def _step_summary(steps):
    return " | ".join(f"{s['name']} exit {s['exit']} ({s['seconds']} s)" for s in steps)


def _error_lines(base, step, n=25):
    """The lines of a failed step most likely to name the cause (compiler/test errors), then its tail."""
    text = read_text(base / f"{step['name']}.stdout.txt") + "\n" + read_text(base / f"{step['name']}.stderr.txt")
    lines = [x for x in text.splitlines() if x.strip()]
    hits = [x for x in lines if re.search(r"(?i)\b(error|fail(ed|ure)?|exception|cannot find|not found|undefined)\b", x)]
    tail = [x for x in lines[-10:] if x not in hits[:n]]
    return [one_line(x, 240) for x in hits[:n] + tail]


# --------------------------------------------------------------------------- baseline / verify

NOISE_DIRS = {".git", ".hg", ".svn", "node_modules", ".venv", "venv", "env", "__pycache__", ".pytest_cache",
              ".mypy_cache", ".tox", ".nox", ".gradle", "site-packages", "CMakeFiles", ".m2", "target", ".idea",
              ".vscode", ".cache", ".npm", ".next", "coverage", "surefire-reports", "test-results", "test-reports",
              "TestResults", ENV_DIR, JUNIT_DIR}
COPY_SKIP = {".git", "node_modules", ".venv", "venv", "env", "__pycache__", ".pytest_cache", ".mypy_cache", ".tox",
             ".nox", ".gradle", "target", "build", "dist", "cmake-build-debug", "cmake-build-release", ".cache",
             "TestResults", ENV_DIR, JUNIT_DIR}
BIN_EXT = {".class", ".jar", ".o", ".a", ".so", ".dylib", ".dll", ".exe", ".pyc", ".whl", ".gz", ".zip", ".tgz"}


def project_files(project):
    """What a clean checkout plus the user's local (even git-ignored) config would contain: git-tracked files,
    plus every other file outside dependency/build/VCS dirs (virtualenvs detected by pyvenv.cfg)."""
    root = Path(project).resolve()
    files = set()
    try:
        r = subprocess.run(["git", "-C", str(root), "ls-files", "-z"], capture_output=True, timeout=60)
        if r.returncode == 0:
            files = {f for f in r.stdout.decode(errors="replace").split("\0") if f and (root / f).is_file()}
    except (OSError, subprocess.SubprocessError):
        pass
    for dp, dns, fns in os.walk(root):
        dns[:] = [x for x in dns if x not in COPY_SKIP and not x.startswith((".venv", "cmake-build"))
                  and not (Path(dp) / x / "pyvenv.cfg").exists()]
        for fn in fns:
            p = Path(dp) / fn
            try:
                if p.is_file() and p.stat().st_size < 50_000_000:
                    files.add(str(p.relative_to(root)))
            except OSError:
                pass
    files.discard("MIGRATION_REPORT.md")
    return sorted(files)


def clean_copy(project, dest):
    root = Path(project).resolve()
    for f in project_files(root):
        src, dst = root / f, dest / f
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst, follow_symlinks=False)


def snapshot(root):
    snap = {}
    for dp, dns, fns in os.walk(root):
        dns[:] = [x for x in dns if x not in NOISE_DIRS and not x.startswith(".venv")]
        for fn in fns:
            p = Path(dp) / fn
            try:
                st = p.stat()
            except OSError:
                continue
            if not p.is_file() or p.suffix.lower() in BIN_EXT or st.st_size > 20_000_000:
                continue
            snap[str(p.relative_to(root))] = (st.st_size, st.st_mtime_ns)
    return snap


def run_in_copy(args, out, label):
    """Copy the project to a fresh dir and run the recorded env steps there. A failed setup or build step stops
    the run; a failed test step does not stop a later run step."""
    if label == "baseline":
        envf = out / "env.json"
        if not envf.is_file():
            sys.exit("No confirmed environment: run `env PROJECT`, confirm the commands with the user, then record "
                     "them with `env PROJECT --use N` (or --test/--run CMD)")
        envc = json.loads(read_text(envf))
        base = out / "baseline"
        if base.exists():
            shutil.rmtree(base)
    else:
        meta_f = out / "baseline" / "meta.json"
        if not meta_f.exists():
            sys.exit(f"No baseline in {out}; run `ud_migrate.py baseline` on the unmodified project first")
        bm = json.loads(read_text(meta_f))
        envc = bm["env"]
        envf = out / "env.json"
        if envf.is_file() and json.loads(read_text(envf)) != envc:
            log("[warn] env.json changed after the baseline; verify keeps the baseline's commands. Rerun `baseline` "
                "on the unmodified project to compare with the new ones.")
        runs = out / "runs"
        runs.mkdir(exist_ok=True)
        base = runs / str(1 + max([int(x.name) for x in runs.iterdir() if x.name.isdigit()] or [0]))
    proj = base / "proj"
    proj.mkdir(parents=True)
    clean_copy(args.project, proj)
    if label != "baseline":
        root = proj.resolve()
        for f in bm["outputs"]:
            p = (proj / f).resolve()
            try:
                p.relative_to(root)
            except ValueError:
                continue
            if p.is_file():
                p.unlink()
    (proj / JUNIT_DIR).mkdir(exist_ok=True)
    before = snapshot(proj)
    t0 = time.time()
    env = dict(os.environ)
    env.update({k: _expand(v, proj) for k, v in (envc.get("env") or {}).items()})
    steps = []
    for st in env_steps(envc):
        if any(s["kind"] in ("setup", "build") and s["exit"] != 0 for s in steps):
            steps.append(dict(st, exit="not run", seconds=0))
        else:
            steps.append(_run_step(st, proj, env, base, args.timeout))
    after = snapshot(proj)
    reports = test_report_files(proj, t0)
    tests = parse_test_results(reports, base, steps)
    skip = {rel(p, proj) for p in reports}
    outputs = sorted(f for f, v in after.items() if before.get(f) != v and Path(f).name not in LOCKFILES
                     and f not in skip and not _is_binary(proj / f))
    (base / "tests.json").write_text(json.dumps(tests, indent=0, sort_keys=True), encoding="utf-8")
    meta = {"env": envc, "steps": steps, "outputs": outputs, "proj": str(proj),
            "seconds": round(time.time() - t0, 1)}
    (base / "meta.json").write_text(json.dumps(meta, indent=1), encoding="utf-8")
    return base, meta, tests


def _is_binary(p):
    try:
        with open(p, "rb") as fh:
            return b"\0" in fh.read(4096)
    except OSError:
        return True


def _norm(text, proj):
    p = Path(proj)
    forms = {str(p), str(p.resolve()), p.as_posix(), p.resolve().as_posix()}
    for f in sorted(forms, key=len, reverse=True):
        text = text.replace(f, "<PROJ>")
    return text.replace("\r\n", "\n")


def _norm_test_out(text, proj):
    """Test-runner output without durations and timestamps, which differ on every run."""
    t = re.sub(r"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d[\d.,:+Z]*", "<ts>", _norm(text, proj))
    return re.sub(r"\b\d+(?:[.,]\d+)?\s?(?:ms|s|sec|secs|seconds|m|min)\b", "<t>", t)


CODE_EXT = {".js", ".mjs", ".cjs", ".ts", ".map", ".tsbuildinfo", ".py", ".java", ".kt", ".c", ".cc", ".cpp", ".h",
            ".hpp", ".cmake", ".d", ".dep", ".make", ".lst"}
DATA_EXT = {".json", ".csv", ".tsv", ".txt", ".xml", ".ndjson", ".jsonl", ".yaml", ".yml", ".html", ".md", ".out",
            ".log", ".sql", ".dat", ".psv", ".tab"}
BUILD_NAMES = {"CMakeCache.txt", "Makefile", "build.ninja", "compile_commands.json", ".ninja_log", ".ninja_deps",
               "install_manifest.txt", "CTestTestfile.cmake", "LastTest.log", "LastTestsFailed.log"}
BUILD_DIRS = {"build", "dist", "lib", "out-tsc", ".next", "cmake-build-debug", "cmake-build-release", "obj", "bin"}


def is_artifact(f):
    """Compiled/generated files a build writes (not app results): never diffed, only counted."""
    p = Path(f)
    if p.suffix.lower() in CODE_EXT or p.name in BUILD_NAMES or p.name.endswith(".d.ts"):
        return True
    if any(x in ("CMakeFiles", "Testing", "__pycache__") for x in p.parts):
        return True
    return bool(p.parts) and p.parts[0] in BUILD_DIRS and p.suffix.lower() not in DATA_EXT


def installed_versions(proj):
    """name -> version of packages installed inside the copy (Python dist-info, node_modules top level)."""
    v = {}
    for dist in proj.glob("**/site-packages/*.dist-info"):
        m = re.match(r"(.+?)-([^-]+)\.dist-info$", dist.name)
        if m:
            v[m.group(1).lower().replace("_", "-")] = m.group(2)
    nm = proj / "node_modules"
    if nm.is_dir():
        for pj in list(nm.glob("*/package.json")) + list(nm.glob("@*/*/package.json")):
            try:
                d = json.loads(read_text(pj))
                v[d.get("name") or pj.parent.name] = d.get("version", "?")
            except ValueError:
                pass
    return v


def version_changes(bproj, nproj, project):
    a, b = installed_versions(bproj), installed_versions(nproj)
    if not a or not b:
        return []
    imported = set()
    for lang in ("python", "nodejs"):
        try:
            for name in project_imports(project, lang):
                imported.add(name.split(".")[0].split("/")[0].lower().replace("_", "-"))
                if name.startswith("@"):
                    imported.add("/".join(name.split("/")[:2]))
        except Exception:  # noqa: BLE001
            pass
    rows, minor = [], 0
    drivers = {"snowflake-connector-python", "snowflake-sdk"}
    for name in sorted(set(a) & set(b)):
        if a[name] == b[name] or name in drivers:
            continue
        mod = PY_IMPORT_ALIASES.get(name, name).lower().replace("_", "-")
        used = name in imported or mod in imported
        if major(a[name]) != major(b[name]):
            rows.append(f"- {name} {a[name]} -> {b[name]} (MAJOR{', imported by the code' if used else ''})")
        elif used:
            rows.append(f"- {name} {a[name]} -> {b[name]} (imported by the code)")
        else:
            minor += 1
    gone = sorted(n for n in set(a) - set(b) if n.split("/")[0] not in ("@types",))
    gone_used = [n for n in gone if n in imported]
    if gone_used:
        rows.append("- no longer installed but imported by the code: " + ", ".join(gone_used))
    if rows:
        rows.insert(0, f"Installed third-party packages, baseline env -> migrated env ({minor} other minor/patch "
                       f"changes, {len(gone)} packages no longer installed). A MAJOR jump of a package the code "
                       "uses is a finding of its own: report it and pin or adapt:")
    return rows


def _preview(p, n):
    t = read_text(p)
    return one_line(t, n)


def cmd_baseline(args):
    out = work_dir(args)
    try:
        dirty = subprocess.run(["git", "-C", str(Path(args.project).resolve()), "status", "--porcelain",
                                "--untracked-files=no"], capture_output=True, text=True, encoding="utf-8",
                               errors="replace", timeout=30).stdout.strip()
    except (OSError, subprocess.SubprocessError):
        dirty = ""
    if dirty:
        print("WARNING: tracked files differ from git HEAD; the baseline must run on the UNMODIFIED project "
              "(e.g. `git stash`, rerun baseline, `git stash pop`):\n  " + "\n  ".join(dirty.splitlines()[:8]))
    base, m, tests = run_in_copy(args, out, "baseline")
    print(f"BASELINE (old driver) in {m['seconds']} s: {_step_summary(m['steps'])}")
    print(f"tests: {_test_summary(tests)}")
    if tests:
        failing = sorted(t for t, s in tests.items() if s == "failed")
        if failing:
            print(f"already failing on the old driver ({len(failing)}): " + ", ".join(failing[:10])
                  + (" ..." if len(failing) > 10 else ""))
    data = [f for f in m["outputs"] if not is_artifact(f)]
    arts = [f for f in m["outputs"] if is_artifact(f)]
    print("result files written by the run: " + (", ".join(data[:30]) or "none")
          + (f"; plus {len(arts)} build/generated files (ignored)" if arts else ""))
    run = next((s for s in m["steps"] if s["kind"] == "run"), None)
    if run:
        so = read_text(base / "run.stdout.txt").splitlines()
        print(f"run stdout {len(so)} lines; tail: " + " | ".join(one_line(x, 160) for x in so[-5:]))
    for f in data[:4]:
        print(f"preview {f}: {_preview(Path(m['proj']) / f, 400)}")
    print(f"old-driver environment for probes (deps installed): {m['proj']}. `verify` diffs these results for "
          "you; do not print them.")
    bad = next((s for s in m["steps"] if s["kind"] in ("setup", "build") and s["exit"] != 0), None)
    if bad:
        print(f"{bad['name']} failed (`{bad['cmd']}`):\n  " + "\n  ".join(_error_lines(base, bad)))
        print("The baseline failed: fix the environment (credentials, toolchain, commands), not the code, then "
              "rerun. Wrong commands: correct them with `env PROJECT ...` and ask the user if unsure.")
    elif tests is None and any(s["kind"] == "test" and s["exit"] != 0 for s in m["steps"]):
        t = next(s for s in m["steps"] if s["kind"] == "test")
        print("tests fail on the old driver:\n  " + "\n  ".join(_error_lines(base, t)))


def _diff(a, b, name, limit):
    import difflib
    d = list(difflib.unified_diff(a.splitlines(), b.splitlines(), f"baseline/{name}", f"new/{name}", lineterm="", n=1))
    d = [one_line(x, 240) if len(x) > 240 else x for x in d]
    return d[:limit] + ([f"... ({len(d) - limit} more diff lines)"] if len(d) > limit else [])


def _compare_tests(bt, nt):
    """Problems and info lines from two test-result maps."""
    problems, info = [], []
    newly = sorted(t for t, s in bt.items() if s == "passed" and nt.get(t) == "failed")
    missing = sorted(t for t in bt if t not in nt)
    fixed = sorted(t for t, s in bt.items() if s == "failed" and nt.get(t) == "passed")
    skipped = sorted(t for t, s in bt.items() if s == "passed" and nt.get(t) == "skipped")
    added = sorted(t for t in nt if t not in bt)
    for label, ids, bad in (("newly FAILING", newly, True), ("missing (ran in the baseline, not now)", missing, True),
                            ("newly skipped", skipped, True), ("now passing (failed in the baseline)", fixed, False),
                            ("new tests", added, False)):
        if ids:
            (problems if bad else info).append(f"{len(ids)} {label}: " + ", ".join(ids[:12])
                                               + (" ..." if len(ids) > 12 else ""))
    return problems, info


def cmd_verify(args):
    out = work_dir(args)
    base_dir = out / "baseline"
    run, m, nt = run_in_copy(args, out, "verify")
    bm = json.loads(read_text(base_dir / "meta.json"))
    bt = json.loads(read_text(base_dir / "tests.json") or "null")
    bproj, nproj = Path(bm["proj"]), Path(m["proj"])
    problems, info, D = [], [], []
    bsteps = {s["name"]: s for s in bm["steps"]}
    for s in m["steps"]:
        b = bsteps.get(s["name"], {})
        if s["exit"] != b.get("exit"):
            problems.append(f"{s['name']} exit {b.get('exit')} -> {s['exit']}")
    failed = next((s for s in m["steps"] if s["exit"] not in (0, "not run")
                   and s["exit"] != bsteps.get(s["name"], {}).get("exit")), None)
    budget = args.max_diff
    if bt is not None and nt is not None:
        p, i = _compare_tests(bt, nt)
        problems += p
        info += i
    else:
        t = next((s for s in m["steps"] if s["kind"] == "test"), None)
        if t and t["exit"] == bsteps.get("test", {}).get("exit"):
            a = _norm_test_out(read_text(base_dir / "test.stdout.txt"), bproj)
            b = _norm_test_out(read_text(run / "test.stdout.txt"), nproj)
            if a != b:
                info.append("test output differs (no per-test results; durations ignored), diff below")
                dl = _diff(a, b, "test.stdout", max(12, budget // 2))
                budget -= len(dl)
                D += dl
    logs = []
    for f in bm["outputs"]:
        if is_artifact(f):
            continue
        a, b = bproj / f, nproj / f
        if not b.exists():
            problems.append(f"result file missing: {f}")
            continue
        ta, tb = _norm(read_text(a), bproj), _norm(read_text(b), nproj)
        if ta != tb:
            if f.endswith(".log") or any(x.startswith("log") for x in Path(f).parts[:-1]):
                logs.append(f)
                continue
            problems.append(f"differs: {f}")
            dl = _diff(ta, tb, f, max(12, budget))
            budget -= len(dl)
            D += dl
    arts_changed = sum(1 for f in set(bm["outputs"]) | set(m["outputs"]) if is_artifact(f))
    new_out = [f for f in m["outputs"] if f not in bm["outputs"] and not is_artifact(f)]
    fresh = []
    if "run" in bsteps and any(s["kind"] == "run" for s in m["steps"]):
        sa = _norm(read_text(base_dir / "run.stdout.txt"), bproj)
        sb = _norm(read_text(run / "run.stdout.txt"), nproj)
        if sa != sb:
            problems.append("run stdout differs")
            D += _diff(sa, sb, "run.stdout", max(12, budget))
        ea = set(_norm(read_text(base_dir / "run.stderr.txt"), bproj).splitlines())
        fresh = [x for x in _norm(read_text(run / "run.stderr.txt"), nproj).splitlines() if x not in ea]
    vers = []
    iv = installed_versions(nproj)
    for k in ("snowflake-connector-python", "snowflake-sdk"):
        if k in iv:
            vers.append(f"{k} {iv[k]} installed")
    for k, dd in detect(nproj).items():
        if k in DRIVERS or k == "jdbc-new-already":
            pins = ", ".join(s for s in dd["specs"] if s and s != "?")
            vers.append(f"{k} pinned {pins}" if pins else f"{k} at {one_line(dd['evidence'][0], 120)}")
    verdict = "IDENTICAL to baseline" if not problems else "DIFFERENT: " + "; ".join(problems[:12])
    print(f"VERIFY run {run.name} in {m['seconds']} s: {_step_summary(m['steps'])}\n-> {verdict}")
    print(f"tests: {_test_summary(nt)}")
    print(f"driver in the migrated copy: {'; '.join(vers) or 'unknown (check the version the app reports)'}")
    if failed:
        print(f"{failed['name']} output (errors first):\n  " + "\n  ".join(_error_lines(run, failed)))
    if fresh:
        print(f"run stderr: {len(fresh)} lines not in the baseline (first 6):\n  "
              + "\n  ".join(one_line(x, 220) for x in fresh[:6]))
    for x in info:
        print(x)
    if D:
        print("\n".join(D))
    if new_out:
        print("result files written only by the migrated run: " + ", ".join(new_out[:15]))
    if logs:
        print("log files differ (not diffed): " + ", ".join(logs[:8]))
    if arts_changed:
        print(f"({arts_changed} build/generated files ignored)")
    vc = version_changes(bproj, nproj, args.project)
    if vc:
        print("\n".join(vc[:15]))
    print(f"new-driver environment for probes: {nproj}   (step logs: {run}/<step>.stdout.txt, .stderr.txt)")


# --------------------------------------------------------------------------- symbols

def _latest_env(out, old):
    if old:
        return out / "baseline" / "proj"
    runs = sorted((x for x in (out / "runs").glob("*") if x.name.isdigit()), key=lambda x: int(x.name)) \
        if (out / "runs").is_dir() else []
    return runs[-1] / "proj" if runs else None


def cmd_symbols(args):
    """Look names up in the driver package installed in a run copy (new by default, --old for the baseline)."""
    out = work_dir(args)
    env = _latest_env(out, args.old)
    if not env or not env.is_dir():
        sys.exit("No run copy yet: run `verify` (new driver) or `baseline` (old driver) first.")
    rx = re.compile("|".join(re.escape(n) for n in args.names), re.I if args.ignore_case else 0)
    hits = []
    roots = [p for p in env.glob("**/site-packages/snowflake") if p.is_dir()]
    roots += [p for p in [env / "node_modules" / "snowflake-sdk"] if p.is_dir()]
    for r in roots:
        for f in r.rglob("*"):
            if f.suffix in (".py", ".pyi", ".ts") and f.is_file() and \
                    (f.suffix != ".ts" or f.name.endswith(".d.ts")):
                for i, line in enumerate(read_text(f).splitlines(), 1):
                    if rx.search(line) and re.search(r"\b(def|class|export|interface|type|function|readonly|"
                                                     r"[A-Za-z_]\w*\??\s*[:(=])", line):
                        hits.append(f"{f.relative_to(env)}:{i}: {one_line(line, 200)}")
    jars = []
    if (env / "pom.xml").exists() or list(env.glob("*.gradle*")):
        m2 = Path.home() / ".m2" / "repository" / "net" / "snowflake"
        pat = "snowflake-jdbc/*/*.jar" if args.old else "snowflake-jdbc-native*/*/*.jar"
        det = detect(env).get("jdbc" if args.old else "jdbc-new-already", {})
        ver = next((s for s in det.get("specs", []) if s and s != "?"), None)
        jars = [j for j in m2.glob(pat) if not ver or f"-{ver}" in j.name]
        jars = [j for j in jars if not j.name.endswith(("-sources.jar", "-javadoc.jar"))][:1]
    for jar in jars:
        import zipfile
        try:
            names = [n for n in zipfile.ZipFile(jar).namelist() if n.endswith(".class") and "$" not in n
                     and n.startswith(("net/snowflake/client/api", "net/snowflake/client/jdbc"))]
        except (OSError, zipfile.BadZipFile):
            names = []
        cls = [n[:-6].replace("/", ".") for n in names if rx.search(n.rsplit("/", 1)[-1][:-6])]
        hits += [f"{jar.name}: class {c}" for c in cls[:20]]
        if shutil.which("javap"):
            whole = set(cls[:4])
            targets = cls[:4] or [n[:-6].replace("/", ".") for n in names][:600]
            for k in range(0, len(targets), 100):
                try:
                    r = subprocess.run(["javap", "-public", "-cp", str(jar)] + targets[k:k + 100],
                                       capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=180)
                except (OSError, subprocess.SubprocessError):
                    break
                cur = None
                for line in r.stdout.splitlines():
                    mh = re.match(r"\S.*?\b(?:class|interface|enum)\s+([\w.$]+)", line)
                    if mh:
                        cur = mh.group(1)
                        continue
                    if not line.startswith("  ") or not cur:
                        continue
                    member = re.sub(r"\b(?:java\.lang|java\.util|java\.sql|net\.snowflake\.client\.api\.\w+)\.", "",
                                    line.strip())
                    if cur in whole or rx.search(line):
                        hits.append(f"{cur.rsplit('.', 1)[-1]}: {member}")
    if not roots and not jars:
        print(f"No driver package found in {env} (ODBC/C: grep the installed driver's headers or docs).")
    print(f"symbols {args.names} in {'OLD' if args.old else 'NEW'} driver ({env}): {len(hits)} hits")
    print("\n".join(hits[:args.limit]) + (f"\n... +{len(hits) - args.limit} more" if len(hits) > args.limit else ""))


# --------------------------------------------------------------------------- read / grep

def _in_work_dir(path, out):
    p = Path(path)
    if p.exists() or p.is_absolute():
        return p
    q = out / path
    return q if q.exists() else p


def _shown(p, out):
    for root in (out, Path.cwd()):
        try:
            return str(Path(p).resolve().relative_to(root.resolve()))
        except ValueError:
            pass
    return str(p)


def cmd_read(args):
    out = work_dir(args)
    for spec in args.files:
        m = re.match(r"(.+?):(\d+)(?:-(\d+))?$", spec)
        if m and not Path(spec).exists():
            path, a, b = m.group(1), int(m.group(2)), int(m.group(3) or m.group(2))
        else:
            path, a, b = spec, None, None
        p = _in_work_dir(path, out)
        if not p.is_file():
            print(f"== {spec}: not found")
            continue
        lines = read_text(p).splitlines()
        if a is None:
            print(f"== {_shown(p, out)} ({len(lines)} lines)")
            print("\n".join(lines))
        else:
            print(f"== {_shown(p, out)}:{a}-{b} (of {len(lines)})")
            print("\n".join(f"{i}: {lines[i - 1]}" for i in range(a, min(b, len(lines)) + 1)))


def _text_files(target):
    if target.is_file():
        yield target
        return
    for dp, dns, fns in os.walk(target):
        dns[:] = sorted(d for d in dns if d not in SKIP_DIRS and not d.startswith(".venv"))
        for fn in sorted(fns):
            p = Path(dp) / fn
            if p.suffix.lower() not in BIN_EXT and not _is_binary(p):
                yield p


def cmd_grep(args):
    out = work_dir(args)
    rx = re.compile(args.pattern, re.I if args.ignore_case else 0)
    targets = [_in_work_dir(t, out) for t in args.paths] or sorted(out.glob("*.md"))
    hits = []
    for t in targets:
        for p in _text_files(t):
            for i, line in enumerate(read_text(p).splitlines(), 1):
                if rx.search(line):
                    hits.append(f"{_shown(p, out)}:{i}: {one_line(line, 300)}")
    print("\n".join(hits[:args.limit]) + (f"\n... +{len(hits) - args.limit} more" if len(hits) > args.limit else ""))
    if not hits:
        print(f"no match for {args.pattern!r}")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    def common(p, project=True):
        if project:
            p.add_argument("project", nargs="?", default=".")
        else:
            p.add_argument("--project", default=".")
        p.add_argument("--out", help="work dir (default: the one `env`/`all` created for this project)")

    def fetch_opts(p):
        p.add_argument("--driver", choices=sorted(DRIVERS))
        p.add_argument("--new-version", help="target new-driver version (default: newest on the registry)")
        p.add_argument("--old-version")
        p.add_argument("--old-major", type=int)
        p.add_argument("--ref", help="git ref of snowflakedb/drivers to read BDs from (default: release tag)")
        p.add_argument("--bd-source", help="offline: local checkout of snowflakedb/drivers or a BD yaml/dir")
        p.add_argument("--no-guides", action="store_true")
        p.add_argument("--real-only", action="store_true", help="scan: ignore fixed-but-different/unknown BDs")

    p = sub.add_parser("env"); common(p)
    p.add_argument("--use", type=int, metavar="N", help="record candidate N as the confirmed environment")
    p.add_argument("--setup", action="append", metavar="CMD", help="setup command (repeat for several; '' for none)")
    p.add_argument("--build", metavar="CMD", help="build command ('' for none)")
    p.add_argument("--test", metavar="CMD", help="test command ('' for none)")
    p.add_argument("--run", metavar="CMD", help="command that runs the app and writes its results ('' for none)")
    p.add_argument("--set", action="append", metavar="KEY=VALUE", help="environment variable for the steps "
                   "(KEY= removes one)")
    p.set_defaults(fn=cmd_env)
    p = sub.add_parser("all"); common(p); fetch_opts(p); p.set_defaults(fn=cmd_all)
    p = sub.add_parser("detect"); common(p); p.set_defaults(fn=cmd_detect)
    p = sub.add_parser("fetch"); common(p, project=False); fetch_opts(p); p.set_defaults(fn=cmd_fetch)
    p = sub.add_parser("deps"); common(p); fetch_opts(p); p.set_defaults(fn=cmd_deps)
    p = sub.add_parser("scan"); common(p); p.add_argument("--real-only", action="store_true")
    p.set_defaults(fn=cmd_scan)
    p = sub.add_parser("show"); p.add_argument("ids", nargs="+"); common(p, project=False)
    p.add_argument("--rationale", action="store_true"); p.add_argument("--full", action="store_true")
    p.set_defaults(fn=cmd_show)
    p = sub.add_parser("doc"); p.add_argument("url"); common(p, project=False); p.set_defaults(fn=cmd_doc)
    p = sub.add_parser("index"); common(p, project=False); p.add_argument("--all", action="store_true")
    p.set_defaults(fn=cmd_index)
    for name, fn in (("baseline", cmd_baseline), ("verify", cmd_verify)):
        p = sub.add_parser(name); common(p)
        p.add_argument("--timeout", type=int, default=1500, help="seconds per step")
        p.add_argument("--max-diff", type=int, default=80, help="max diff lines printed")
        p.set_defaults(fn=fn)
    p = sub.add_parser("symbols"); p.add_argument("names", nargs="+"); common(p, project=False)
    p.add_argument("--old", action="store_true", help="look in the baseline (old driver) copy")
    p.add_argument("-i", "--ignore-case", action="store_true"); p.add_argument("--limit", type=int, default=40)
    p.set_defaults(fn=cmd_symbols)
    p = sub.add_parser("read"); p.add_argument("files", nargs="+", metavar="FILE[:A-B]"); common(p, project=False)
    p.set_defaults(fn=cmd_read)
    p = sub.add_parser("grep"); p.add_argument("pattern"); p.add_argument("paths", nargs="*")
    common(p, project=False)
    p.add_argument("-i", "--ignore-case", action="store_true"); p.add_argument("--limit", type=int, default=60)
    p.set_defaults(fn=cmd_grep)
    for s in (sys.stdout, sys.stderr):
        s.reconfigure(encoding="utf-8", errors="replace")
    args = ap.parse_args()
    args.driver_given = bool(getattr(args, "driver", None))
    for k in ("driver", "new_version", "old_version", "old_major", "ref", "bd_source", "no_guides", "real_only"):
        if not hasattr(args, k):
            setattr(args, k, None)
    args.fn(args)


if __name__ == "__main__":
    main()
