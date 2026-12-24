#!/usr/bin/env python3
"""Reject new lint suppressions in first-party Rust, including inactive cfgs."""
from pathlib import Path
import re
import subprocess
import sys
import tomllib

# Strip comments and literals before matching attributes, including attributes
# in macro bodies. Keep newlines for diagnostics. Rust block comments nest.
TOKEN = re.compile(r"""//[^\n]*|/\*|(?:b|c)?r(\#*)".*?"\1|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])'""", re.S)
BLOCK = re.compile(r"/\*|\*/")
ATTR = re.compile(r"#\s*!?\s*\[(?:\s*cfg_attr\s*\([^]]*?\b)?\s*(?:r#)?(?:allow|expect)\s*\([^]]*\]")
FLAGS = re.compile(r"(?:^|\s)(?:-A|--allow(?:=|\s|$)|--cap-lints(?:=|\s|$))")


def code(src):
    pos = 0
    while m := TOKEN.search(src, pos):
        yield src[pos:m.start()]
        pos = m.end()
        if m[0] == "/*":
            depth = 1
            for end in BLOCK.finditer(src, pos):
                depth += 1 if end[0] == "/*" else -1
                if not depth:
                    pos = end.end()
                    break
        yield " " + "\n" * src.count("\n", m.start(), pos)
    yield src[pos:]


def rust(src):
    clean = "".join(code(src))
    for m in ATTR.finditer(clean):
        yield clean.count("\n", 0, m.start()) + 1, " ".join(m[0].split())


def config(data, keys=()):
    if isinstance(data, dict):
        for key, value in data.items():
            yield from config(value, (*keys, key))
    elif isinstance(data, list):
        yield from config(" ".join(map(str, data)), keys)
    elif isinstance(data, str):
        if ("lints" in keys and data == "allow") or (
            any(k.lower().endswith("rustflags") for k in keys) and FLAGS.search(data)
        ):
            yield 1, ".".join(keys) + " = " + data


def scan():
    paths = subprocess.check_output(["git", "ls-files", "-z"]).decode().split("\0")
    for name in paths:
        p = Path(name)
        if not name or name.startswith("vendor/") or p.is_symlink() or not p.is_file():
            continue
        if p.suffix == ".rs":
            items = rust(p.read_text())
        elif p.name == "Cargo.toml" or (p.parent.name == ".cargo" and p.name in ("config", "config.toml")):
            items = config(tomllib.loads(p.read_text()))
        else:
            continue
        for line, rule in items:
            yield name, line, rule


def main():
    if not __debug__:
        raise SystemExit("Run this gate without Python optimization")
    assert len(list(rust('/* /* inner */ */ #![allow(x)] #[cfg_attr(any(a,b), expect(y))]'))) == 2
    assert list(rust('#[ /* why */ allow\n (dead_code, reason="a") ] fn demo() {}'))
    assert list(rust('#[cfg_attr(test, cfg_attr(unix, expect(dead_code)))]'))
    assert not list(rust('// #[allow(x)]\nlet a = r##"#[expect(y)]"##;'))
    assert list(config({"workspace": {"lints": {"rust": {"unused": {"level": "allow"}}}}}))
    assert list(config({"build": {"rustflags": ["-A", "warnings"]}}))
    assert list(config({"env": {"RUSTFLAGS": "--cap-lints allow"}}))
    assert list(config({"target": {"cfg(unix)": {"rustflags": ["-Adead_code"]}}}))
    assert not list(config({"lints": {"rust": {"unused": "deny"}}}))
    failed = False
    for name, line, rule in scan():
        print(f"{name}:{line} remove lint suppression {rule}")
        failed = True
    if not failed:
        print("First-party lint suppressions: 0")
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
