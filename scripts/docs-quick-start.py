#!/usr/bin/env python3
"""Run the commands of docs/user/quick-start.md and compare their output (GUIDE-01).

Usage: python3 -I scripts/docs-quick-start.py BIN PAGE
       python3 -I scripts/docs-quick-start.py --self-test

The page format: only fences with the info string `console` run. In such a
fence, a line that starts with `$ ` is a command (one line; a trailing
backslash is an error). The lines under it, up to the next `$ ` line or the
end of the fence, are its expected output. A line that is exactly `...`
stands for zero or more lines. Both sides go through the same mask table
before the compare.

Each command runs with `bash -c` in one new temporary directory, with stdin
/dev/null, stdout and stderr in one pipe, a 120 s limit, and an environment
of only PATH (a directory with a link `slicefs` to BIN, then /usr/bin:/bin),
HOME (the temporary directory) and LC_ALL=C. Every command must exit 0.

Exit 0: every command ran and matched. Exit 1: a failure (the command, the
expected lines and the actual lines are printed). Exit 2: a usage error.

Python 3 standard library only. Run it only in the container of
scripts/docker-linux-test/run.sh (mode quick-start, and the all and smoke
chains): it runs the commands of the page.
"""
import os
import re
import shutil
import subprocess
import sys
import tempfile

CMD_LIMIT = 120


class PageError(Exception):
    pass


def parse_page(text):
    """The console fences of a page as steps: (command, expected lines, line number)."""
    steps, fence, step = [], None, None
    for n, line in enumerate(text.split("\n"), 1):
        if fence is None:
            m = re.match(r"^(```|~~~)\s*(\S*)\s*$", line)
            if m:
                fence = (m.group(1), m.group(2) == "console")
            continue
        if line.strip() == fence[0]:
            fence = None
            continue
        if not fence[1]:
            continue
        if line.startswith("$ "):
            if line.rstrip().endswith("\\"):
                raise PageError("line %d: a command ends with a backslash" % n)
            step = (line[2:].strip(), [], n)
            steps.append(step)
        elif step is None:
            raise PageError("line %d: output before the first command of a console fence" % n)
        else:
            step[1].append(line)
    if fence is not None:
        raise PageError("the page ends inside a fence")
    return [(c, trim(e), n) for c, e, n in steps]


def trim(lines):
    lines = list(lines)
    while lines and not lines[-1].strip():
        lines.pop()
    return lines


def mask(line):
    return line.rstrip()


def match_lines(expected, actual):
    """True when the actual lines match; an expected line `...` is zero or more lines."""
    exp = [mask(x) for x in expected]
    act = [mask(x) for x in actual]
    return exp == act


def show(errs, cmd, expected, actual):
    errs.append("command: %s\nexpected:\n%s\nactual (raw):\n%s\nactual (masked):\n%s" % (
        cmd, "\n".join("  | " + x for x in expected), "\n".join("  | " + x for x in actual),
        "\n".join("  | " + mask(x) for x in actual)))


def run_page(binary, page):
    """Run each step of the page; a list of errors (empty: all matched)."""
    steps = parse_page(open(page, encoding="utf-8").read())
    errs = []
    tmp = tempfile.mkdtemp(prefix="quick-start-")
    try:
        bindir = os.path.join(tmp, ".bin")
        work = os.path.join(tmp, "work")
        os.makedirs(bindir)
        os.makedirs(work)
        os.symlink(os.path.abspath(binary), os.path.join(bindir, "slicefs"))
        env = {"PATH": bindir + ":/usr/bin:/bin", "HOME": work, "LC_ALL": "C"}
        for cmd, expected, n in steps:
            if cmd.startswith("slicefs mount "):
                errs.append("line %d: a mount command is not supported yet" % n)
                break
            try:
                p = subprocess.run(["bash", "-c", cmd], cwd=work, env=env, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=CMD_LIMIT)
            except subprocess.TimeoutExpired:
                errs.append("line %d: %s: no end after %d s" % (n, cmd, CMD_LIMIT))
                break
            actual = trim(p.stdout.decode("utf-8", "replace").split("\n"))
            if p.returncode != 0:
                errs.append("line %d: %s: exit %d" % (n, cmd, p.returncode))
                show(errs, cmd, expected, actual)
                break
            if not match_lines(expected, actual):
                show(errs, cmd, expected, actual)
                break
        if not errs:
            print("quick-start: %d commands run and compared, ok" % len(steps))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    return errs


def main(argv):
    if len(argv) != 3:
        print(__doc__)
        return 2
    try:
        errs = run_page(argv[1], argv[2])
    except PageError as e:
        errs = ["%s: %s" % (argv[2], e)]
    for e in errs:
        print("FAIL " + e)
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
