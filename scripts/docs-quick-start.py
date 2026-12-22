#!/usr/bin/env python3
"""Run the commands of docs/user/quick-start.md and compare their output (GUIDE-01).

Usage: python3 -I scripts/docs-quick-start.py BIN PAGE
       python3 -I scripts/docs-quick-start.py --self-test

The page format: only fences whose info text starts with the word `console`
run. A fence opens with 3 or more backticks or tildes; only a line of the
same character, at least as many, closes it. The page must have commands,
each line of the page that starts with `$ ` must be a command of a console
fence, and the page must have a `slicefs mount` and a `slicefs unmount`
step; else the runner fails before it runs anything. In a console
fence, a line that starts with `$ ` is a command (one line; a trailing
backslash is an error). The lines under it, up to the next `$ ` line or the
end of the fence, are its expected output. A line that is exactly `...`
stands for zero or more lines, but never for a line with WARNING, ERROR,
panicked or error:. Both sides go through the same mask table
before the compare. A number of the TOLERANT table (CAS bytes, Overall
ratio) must be within 1% of the number on the page.

Each command runs with `bash -c` in one new temporary directory, with stdin
/dev/null, stdout and stderr in one pipe, a 120 s limit, and an environment
of only PATH (a directory with a link `slicefs` to BIN, then /usr/bin:/bin),
HOME (the temporary directory) and LC_ALL=C. Every command must exit 0.

A command that starts with `slicefs mount ` runs in the background (the page
calls it the first terminal). The runner waits until its output has a line
that starts with `SliceFS mounted at` (limit 60 s), goes on with the next
commands, and compares the output of the mount after the process ended
(limit 60 s after the `slicefs unmount` command returned). One mount at a
time; a mount that still runs at the end of the page is an error. All steps
together have a limit of 240 s; each wait is also cut to the time that is
left. On SIGTERM (the outer `timeout -k 30 300` of run.sh) the runner stops
the step, prints a FAIL line for it with the mount output so far, and cleans
up. On a failure, the runner unmounts with the store and the mount point of
the page's mount command (`slicefs unmount --store STORE MNT`, 15 s; an
error of it is a FAIL line), kills the process group of the mount (then
waits 10 s) and removes the temporary directory (a path it cannot remove is
a FAIL line).
On success it prints one line and no mount output.

Exit 0: every command ran and matched. Exit 1: a failure (the command, the
expected lines and the actual lines are printed). Exit 2: a usage error.

Python 3 standard library only. Run it only in the container of
scripts/docker-linux-test/run.sh (mode quick-start, and the all and smoke
chains): it runs the commands of the page.
"""
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time

CMD_LIMIT = 120
MOUNT_READY_LIMIT = 60
MOUNT_EXIT_LIMIT = 60
# All steps of the page together; each wait above is also cut to the time
# that is left. The cleanup after a failure has its own 15 s + 10 s. So the
# whole run ends in TOTAL_LIMIT + 25 s; the outer `timeout -k 30 300` of
# run.sh is longer, and its SIGTERM leaves 30 s for the cleanup.
TOTAL_LIMIT = 240
CLEANUP_UNMOUNT_LIMIT = 15
CLEANUP_WAIT_LIMIT = 10
POLL = 0.1


class Stopped(Exception):
    """SIGTERM arrived (for example from the outer `timeout`)."""


def on_sigterm(signum, frame):
    # Only once: the cleanup after it must not be stopped again.
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    raise Stopped()

# The mask table: (regex, replacement, reason). Change a row only from what a
# run shows, and give each row its reason.
MASKS = [
    (r"^Workers: \d+ \((default|set)\)$", r"Workers: N (\1)",
     "the default count is half the CPUs (pool::default_workers); the word default or set stays exact"),
    (r"^(CAS bytes\s*: )\d+(?:\.\d+)? [KMGT]?i?B \(", r"\1SIZE (",
     "the size in KiB follows the byte count, which a TOLERANT row compares"),
]

# The numbers that can differ a little between runs: (regex, relative
# tolerance, reason with the values seen). The group `n` is the number; it
# must be within the tolerance of the number on the page. All other text of
# the line must be equal (after the masks). A large change fails: if
# compression or chunk dedup breaks, CAS bytes goes to about 589000 and the
# ratio to about 2.00x.
TOLERANT = [
    (r"^CAS bytes\s*: .*\((?P<n>\d+) bytes\)", 0.01,
     "page 70454 bytes, 4 packs (the run of plan 61-07: the first commit of the new branch at the mount start adds one small pack; before it 69872 bytes, 3 packs, plan 59-02, and probes of 69867 and 69866 bytes); the packed size differs by a few bytes; the pack count stays exact"),
    (r"^Overall ratio\s*: (?P<n>\d+\.\d+)x", 0.01,
     "page 16.72x; 1177790 / 70454 bytes is 16.72x (logical bytes / CAS bytes, so it follows the CAS bytes)"),
]


# A line that `...` does not stand for: the mount output must not hide a
# warning, an error or a panic (for example `[ts] WARNING: no signal handlers`).
NOT_IN_DOTS = r"WARNING|ERROR|panicked|\b[Ee]rror:"


class PageError(Exception):
    pass


def parse_page(text):
    """The console fences of a page as steps: (command, expected lines, line number)."""
    steps, fence, step = [], None, None
    for n, line in enumerate(text.split("\n"), 1):
        if fence is None:
            # 3 or more backticks or tildes; the first word of the info text
            # is the language (```console title is a console fence).
            m = re.match(r"^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)", line)
            if m:
                fence = (m.group(1), m.group(2) == "console")
                step = None
            continue
        # Only the same character, at least as many, and nothing else closes.
        if re.match(r"^ {0,3}%s{%d,}\s*$" % (re.escape(fence[0][0]), len(fence[0])), line):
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


def check_steps(text, steps):
    """The page has commands, every `$ ` line of the page is one of them, and
    the page mounts and unmounts. A fence that the parser does not read as
    console (a changed info text) must not drop commands without an error."""
    if not steps:
        raise PageError("no `console` fence with a `$ ` command")
    dollar = sum(1 for line in text.split("\n") if line.startswith("$ "))
    if dollar != len(steps):
        raise PageError("%d `$ ` lines on the page, but %d commands in console fences" % (dollar, len(steps)))
    for word in ("slicefs mount ", "slicefs unmount "):
        if not any(c.startswith(word) for c, _, _ in steps):
            raise PageError("the page has no `%s` step" % word.strip())


def unmount_args(mount_cmd):
    """The `slicefs unmount` arguments for a `slicefs mount` command of the
    page: its `--store` (when given) and its mount point (the last word)."""
    words = shlex.split(mount_cmd)[2:]
    store = None
    for i, w in enumerate(words):
        if w == "--store" and i + 1 < len(words):
            store = words[i + 1]
        elif w.startswith("--store="):
            store = w[len("--store="):]
    return ["unmount"] + (["--store", store] if store else []) + words[-1:]


def trim(lines):
    lines = list(lines)
    while lines and not lines[-1].strip():
        lines.pop()
    return lines


def mask(line):
    line = line.rstrip()
    for regex, repl, _ in MASKS:
        line = re.sub(regex, repl, line)
    return line


def same_line(expected, actual):
    """One expected line and one actual line: equal after the masks, and a
    TOLERANT number within its tolerance."""
    for regex, tol, _ in TOLERANT:
        me, ma = re.match(regex, expected), re.match(regex, actual)
        if me and ma:
            blank = lambda line, m: line[:m.start("n")] + "#" + line[m.end("n"):]  # noqa: E731
            x, y = float(me.group("n")), float(ma.group("n"))
            return mask(blank(expected, me)) == mask(blank(actual, ma)) and abs(y - x) <= tol * abs(x)
    return mask(expected) == mask(actual)


def match_lines(expected, actual):
    """True when the actual lines match; an expected line `...` is zero or more lines."""
    exp = [x.rstrip() for x in expected]
    act = [x.rstrip() for x in actual]

    def at(i, j):
        if i == len(exp):
            return j == len(act)
        if exp[i] == "...":
            # `...` stands for lines with times and counts, never for a
            # warning, an error or a panic.
            for k in range(j, len(act) + 1):
                if at(i + 1, k):
                    return True
                if k < len(act) and re.search(NOT_IN_DOTS, act[k]):
                    return False
            return False
        return j < len(act) and same_line(exp[i], act[j]) and at(i + 1, j + 1)

    return at(0, 0)


def show(errs, cmd, expected, actual):
    errs.append("command: %s\nexpected:\n%s\nactual (raw):\n%s\nactual (masked):\n%s" % (
        cmd, "\n".join("  | " + x for x in expected), "\n".join("  | " + x for x in actual),
        "\n".join("  | " + mask(x) for x in actual)))


def lines_of(raw):
    return trim(raw.decode("utf-8", "replace").split("\n"))


def run_page(binary, page):
    """Run each step of the page; a list of errors (empty: all matched)."""
    text = open(page, encoding="utf-8").read()
    steps = parse_page(text)
    check_steps(text, steps)
    errs = []
    tmp = tempfile.mkdtemp(prefix="quick-start-")
    mount = None  # (process, output file, command, expected lines, line number)
    bindir = os.path.join(tmp, ".bin")
    work = os.path.join(tmp, "work")
    env = {"PATH": bindir + ":/usr/bin:/bin", "HOME": work, "LC_ALL": "C"}
    deadline = time.monotonic() + TOTAL_LIMIT
    cur = None  # (line number, command) of the step that runs now

    def limit(each):
        """The wait of one step: its own limit, cut to the time left."""
        return max(0.0, min(each, deadline - time.monotonic()))

    try:
        os.makedirs(bindir)
        os.makedirs(work)
        os.symlink(os.path.abspath(binary), os.path.join(bindir, "slicefs"))
        for cmd, expected, n in steps:
            cur = (n, cmd)
            if time.monotonic() >= deadline:
                errs.append("line %d: %s: the total limit of %d s ran out before this step" % (n, cmd, TOTAL_LIMIT))
                break
            if cmd.startswith("slicefs mount "):
                if mount is not None:
                    errs.append("line %d: a second mount while the mount of line %d runs" % (n, mount[4]))
                    break
                out = os.path.join(tmp, "mount-%d.out" % n)
                with open(out, "wb") as f:
                    proc = subprocess.Popen(["bash", "-c", cmd], cwd=work, env=env, stdin=subprocess.DEVNULL,
                                            stdout=f, stderr=subprocess.STDOUT, start_new_session=True)
                mount = (proc, out, cmd, expected, n)
                wait = limit(MOUNT_READY_LIMIT)
                end = time.monotonic() + wait
                ready = False
                while time.monotonic() < end:
                    with open(out, "rb") as f:
                        if any(x.startswith("SliceFS mounted at") for x in lines_of(f.read())):
                            ready = True
                            break
                    if proc.poll() is not None:
                        break
                    time.sleep(POLL)
                if not ready:
                    with open(out, "rb") as f:
                        actual = lines_of(f.read())
                    why = "ended (exit %d)" % proc.returncode if proc.poll() is not None else \
                        "printed no `SliceFS mounted at` line in %d s" % wait
                    errs.append("line %d: %s: the mount %s" % (n, cmd, why))
                    show(errs, cmd, expected, actual)
                    break
                continue
            wait = limit(CMD_LIMIT)
            try:
                p = subprocess.run(["bash", "-c", cmd], cwd=work, env=env, stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=wait)
            except subprocess.TimeoutExpired:
                errs.append("line %d: %s: no end after %d s" % (n, cmd, wait))
                break
            actual = lines_of(p.stdout)
            if p.returncode != 0:
                errs.append("line %d: %s: exit %d" % (n, cmd, p.returncode))
                show(errs, cmd, expected, actual)
                break
            if not match_lines(expected, actual):
                show(errs, cmd, expected, actual)
                break
            if cmd.startswith("slicefs unmount ") and mount is not None:
                proc, out, mcmd, mexp, mn = mount
                wait = limit(MOUNT_EXIT_LIMIT)
                try:
                    proc.wait(timeout=wait)
                except subprocess.TimeoutExpired:
                    errs.append("line %d: %s: the mount did not end %d s after the unmount" % (mn, mcmd, wait))
                    break
                mount = None
                with open(out, "rb") as f:
                    mact = lines_of(f.read())
                if proc.returncode != 0:
                    errs.append("line %d: %s: exit %d" % (mn, mcmd, proc.returncode))
                    show(errs, mcmd, mexp, mact)
                    break
                if not match_lines(mexp, mact):
                    show(errs, mcmd, mexp, mact)
                    break
        if not errs and mount is not None:
            errs.append("line %d: %s: the mount still runs at the end of the page" % (mount[4], mount[2]))
        if not errs:
            print("quick-start: %d commands run and compared, ok" % len(steps))
    except Stopped:
        errs.append("line %d: %s: stopped by SIGTERM" % cur if cur else "stopped by SIGTERM before the first step")
        if mount is not None:
            with open(mount[1], "rb") as f:
                show(errs, mount[2] + " (the output so far)", mount[3], lines_of(f.read()))
    finally:
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        if mount is not None and mount[0].poll() is None:
            # The paths of the page's own mount command, not fixed ones.
            ucmd = unmount_args(mount[2])
            try:
                u = subprocess.run([os.path.join(bindir, "slicefs")] + ucmd, cwd=work, env=env,
                                   stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                   timeout=CLEANUP_UNMOUNT_LIMIT)
                if u.returncode != 0:
                    errs.append("cleanup: slicefs %s: exit %d: %s" % (
                        " ".join(ucmd), u.returncode, " | ".join(lines_of(u.stdout))[:300]))
            except subprocess.TimeoutExpired:
                errs.append("cleanup: slicefs %s: no end after %d s" % (" ".join(ucmd), CLEANUP_UNMOUNT_LIMIT))
            try:
                os.killpg(mount[0].pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                mount[0].wait(timeout=CLEANUP_WAIT_LIMIT)
            except subprocess.TimeoutExpired:
                pass
        left = []
        if sys.version_info >= (3, 12):
            shutil.rmtree(tmp, onexc=lambda func, path, exc: left.append("%s (%s)" % (path, exc)))
        else:
            shutil.rmtree(tmp, onerror=lambda func, path, exc: left.append("%s (%s)" % (path, exc[1])))
        if left:
            errs.append("cleanup: cannot remove %d paths of the temporary directory, the first: %s" % (len(left), left[0]))
    return errs


def self_test():
    failed = []

    def expect(name, got, want):
        if got != want:
            failed.append("%s: got %r, want %r" % (name, got, want))

    page = ("# P\n\n```console\n$ slicefs store create ./store\ncreated\n\n$ slicefs mount --store ./store ./mnt\n"
            "Workers: 4 (default)\n...\nSliceFS unmounted.\n```\n\n```text\n$ not run\n```\n\n"
            "```console\n$ ls\na\n```\n")
    steps = parse_page(page)
    expect("parse: the commands", [s[0] for s in steps],
           ["slicefs store create ./store", "slicefs mount --store ./store ./mnt", "ls"])
    expect("parse: the expected lines", [s[1] for s in steps],
           [["created"], ["Workers: 4 (default)", "...", "SliceFS unmounted."], ["a"]])
    for name, text in (("a trailing backslash", "```console\n$ ls \\\n```\n"),
                       ("output before a command", "```console\nx\n$ ls\n```\n")):
        try:
            parse_page(text)
            failed.append("parse: %s is no error" % name)
        except PageError:
            pass
    # CR-02: a page that the runner cannot read must fail, not run 0 commands.
    def page_error(text):
        try:
            check_steps(text, parse_page(text))
        except PageError as e:
            return str(e)
        return None
    good_page = "```console\n$ slicefs mount --store ./s ./m\nok\n```\n\n```console\n$ slicefs unmount ./m\n```\n"
    expect("a good page", page_error(good_page), None)
    expect("the cleanup unmount of a mount command", unmount_args("slicefs mount --workers 2 --store ./s ./m"),
           ["unmount", "--store", "./s", "./m"])
    expect("the cleanup unmount, --store=", unmount_args("slicefs mount --store=a/b mnt"), ["unmount", "--store", "a/b", "mnt"])
    expect("repro 1: console fences changed to sh", page_error(good_page.replace("```console", "```sh")) is not None, True)
    title = "```console title\n$ echo a\na\n```\n\n```console\n$ false\n```\n"
    expect("repro 2: a console fence with info text", [s[0] for s in parse_page(title)], ["echo a", "false"])
    four = "````text\nx\n```\ny\n````\n\n```console\n$ false\n```\n"
    expect("repro 3: a 4-backtick fence closes only with 4 or more", [s[0] for s in parse_page(four)], ["false"])
    expect("a $ line outside a console fence", page_error(good_page + "\n```sh\n$ rm -rf x\n```\n") is not None, True)
    expect("no unmount step", page_error("```console\n$ slicefs mount --store ./s ./m\n```\n") is not None, True)
    expect("... for zero lines", match_lines(["a", "...", "b"], ["a", "b"]), True)
    expect("... for three lines", match_lines(["a", "...", "b"], ["a", "1", "2", "3", "b"]), True)
    expect("two ... in one block", match_lines(["...", "a", "...", "b", "..."], ["x", "a", "y", "z", "b"]), True)
    expect("a missing line", match_lines(["a", "b", "c"], ["a", "c"]), False)
    expect("... does not stand for a WARNING line", match_lines(["a", "...", "b"], ["a", "[t] WARNING: no signal handlers", "b"]), False)
    expect("... does not stand for a panic", match_lines(["a", "...", "b"], ["a", "thread 'w' panicked at x", "b"]), False)
    expect("... does not stand for an error", match_lines(["...", "b"], ["Error: commit failed", "b"]), False)
    expect("... stands for pack lines", match_lines(["a", "...", "b"], ["a", "[t=1.002][pack] sync 3 packs", "b"]), True)
    expect("a missing line after ...", match_lines(["a", "...", "c"], ["a", "b"]), False)
    cas = "CAS bytes        : %s (%d bytes) (3 packs)"
    expect("CAS bytes, a few bytes apart", same_line(cas % ("68.23 KiB", 69872), cas % ("68.22 KiB", 69866)), True)
    expect("CAS bytes, another pack count",
           same_line(cas % ("68.23 KiB", 69872), (cas % ("68.23 KiB", 69872)).replace("3 packs", "4 packs")), False)
    expect("CAS bytes, a large rise (compression broken)", same_line(cas % ("68.23 KiB", 69872), cas % ("575.09 KiB", 588895)), False)
    expect("CAS bytes, 2% apart", same_line(cas % ("68.23 KiB", 69872), cas % ("69.60 KiB", 71270)), False)
    logical = "Logical bytes    : 1.12 MiB (%d bytes)"
    expect("Logical bytes that differ", same_line(logical % 1177790, logical % 1177791), False)
    expect("Workers 2 and 4 (default)", mask("Workers: 2 (default)") == mask("Workers: 4 (default)"), True)
    expect("Workers 4 (set) and 4 (default)", mask("Workers: 4 (set)") == mask("Workers: 4 (default)"), False)
    ratio = "Overall ratio    : %sx (logical / CAS bytes; block dedup and format cost included)"
    expect("Overall ratio, 16.86x and 16.87x", same_line(ratio % "16.86", ratio % "16.87"), True)
    expect("Overall ratio, a large drop (dedup broken)", same_line(ratio % "16.86", ratio % "2.00"), False)
    expect("Overall ratio, other text", same_line(ratio % "16.86", (ratio % "16.86").replace("block dedup", "dedup")), False)
    if failed:
        print("SELFTEST FAILED")
        print("\n".join(failed))
        return 1
    print("SELFTEST ok")
    return 0


def main(argv):
    if argv[1:] == ["--self-test"]:
        return self_test()
    if len(argv) != 3:
        print(__doc__)
        return 2
    signal.signal(signal.SIGTERM, on_sigterm)
    try:
        errs = run_page(argv[1], argv[2])
    except PageError as e:
        errs = ["%s: %s" % (argv[2], e)]
    for e in errs:
        print("FAIL " + e)
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
