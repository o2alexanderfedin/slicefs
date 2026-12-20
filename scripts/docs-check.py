#!/usr/bin/env python3
"""Mechanical checks of the user and design pages about refs.

Run from the repository root: python3 -I scripts/docs-check.py MODE ARGS...

  selftest                        check the checks on fixtures
  pages [--no-stale] PAGE...      home paths, links, anchors, stale terms, flags
  facts SUMMARY PAGE...           the fact table of the SUMMARY against the code
  same-facts DRAFT FINAL          the rewrite changed no span, number, link or code line
  inbound PAGE...                 every link in README.md and docs/ to a PAGE resolves
  summary SUMMARY [BASE [HEAD]]   every changed page has a row in the af:plain table
                                  (with HEAD: the pages of BASE...HEAD only)
  stale PAGE...                   report only: the stale and the later terms (exit 0)
  commands [--write] BIN          docs/user/commands.md equals the --help text of BIN
                                  (with --write: make the block of the page again)
  index                           the pages table of docs/user/README.md lists every
                                  page of docs/user, each listed page exists, and
                                  README.md links docs/user/README.md

Python 3 standard library only. It reads files and runs `git` (and BIN for
`commands`); no network.
"""
import collections
import contextlib
import difflib
import os
import re
import subprocess
import sys
import tempfile
import textwrap

# Words of the removed model. Each entry: (regex, regex of a line that allows it or None).
STALE = [
    (r"\bregistry\b", None),
    (r"\bRefPut\b", None),
    (r"\bRefDel\b", None),
    (r"\bcheckpoint\b", None),
    (r"\bdefault branch\b", r"\bno default branch\b|\bhas no default\b|\bthere is no default\b"),
    (r"\broot (?:un)?set\b", r"refus|not supported"),
    (r"collection is off", None),
    (r"\b[Pp]lan 41-", None),
    (r"\b[Pp]hase 41\b", None),
    (r"mount\.lock", None),  # the base has no such file (plan 41-23 removed it)
    (r"roots/<id>\.lock", None),
]
# Words that need a later plan; `stale` reports them, `pages` does not fail on them.
LATER = [r"\bRootUpdate\b", r"store format 9", r"\bGC mark\b", r"\bsegments?\b", r"--full"]
# Flags of other programs and of clap itself (never a flag of slicefs).
FLAGS_OTHER = {
    "--help": "clap built-in",
    "--version": "clap built-in",
    "--reflink": "cp",
    "--release": "cargo",
    "--workspace": "cargo",
    "--test": "cargo",
    "--exact": "cargo test (the test binary)",
    "--nocapture": "cargo test (the test binary)",
    "--verify-tag": "gh release edit",
    "--tags": "git ls-remote",
    "--cask": "brew install",
    "--rm": "docker run",
    "--device": "docker run",
    "--cap-add": "docker run",
    "--security-opt": "docker run",
    "--ignore-missing": "sha256sum and shasum",
    "--failed": "gh run rerun",
}
# Flags of other programs that are also plausible wrong slicefs flags (for
# example `slicefs root list --format json`). Each is accepted only when its
# program is the last command word before it in the same code line or span.
FLAGS_PROGRAM = {
    "--pattern": "gh",  # gh release download
    "--dir": "gh",  # gh release download
    "--format": "gh",  # gh attestation verify
    "--strip-components": "tar",
    "--hostname": "docker",  # docker run
    "--propagation": "unshare",
    # The scripts of scripts/bench/vs-direct (the report slicefs-vs-direct-disk.md).
    "--quick": ("run-all.sh", "run-linux.sh", "run-macos.sh", "linux-in.sh", "images-in.sh"),
    "--rounds": ("run-all.sh", "run-linux.sh", "run-macos.sh", "linux-in.sh", "images-in.sh"),
    "--data": ("run-macos.sh",),
    "--raw": ("run-linux.sh", "run-macos.sh"),
    "--work": ("run-linux.sh", "run-macos.sh"),
    "--check": ("make-report.py",),
    # The scripts of scripts/bench/orbstack-images (the report orbstack-images-on-slicefs.md).
    "--part": ("run-all.sh", "run-linux.sh", "linux-in.sh", "images-in.sh"),
    "--keep-volume": ("run-all.sh", "run-linux.sh"),
    "--remove-pulled": ("run-all.sh",),
}
# A command word: a program name at the start or after a space or a shell
# operator; `o2alexanderfedin/slicefs` and `slicefs-fusetest` are not one.
COMMAND = re.compile(r"(?:^|(?<=[\s;|&(]))(?:scripts/bench/(?:vs-direct|orbstack-images|build-cache)/)?"
                     r"(slicefs|gh|tar|docker|unshare|run-all\.sh|run-linux\.sh|run-macos\.sh|linux-in\.sh|images-in\.sh|make-report\.py)(?=\s|$)")

FENCE = re.compile(r"^\s*(```|~~~)")
SPAN = re.compile(r"`([^`\n]+)`")
LINK = re.compile(r"(?<!\!)\[[^\]]*\]\(([^)\s]+)\)")
FLAG = re.compile(r"(?<![\w-])--[a-z][a-z0-9-]*")
NUMBER = re.compile(r"\d+(?:[.,]\d+)*")


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def split(text):
    """Lines as (number, text, in_fence)."""
    out, fence = [], False
    for n, line in enumerate(text.split("\n"), 1):
        if FENCE.match(line):
            out.append((n, line, True))
            fence = not fence
        else:
            out.append((n, line, fence))
    return out


def slug(heading):
    h = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading)
    h = h.replace("`", "").replace("*", "").strip().lower()
    h = re.sub(r"[^\w\- ]", "", h)
    return h.replace(" ", "-")


def anchors(text):
    seen, out = collections.Counter(), set()
    for _, line, fenced in split(text):
        m = re.match(r"^#{1,6}\s+(.*?)\s*#*\s*$", line)
        if m and not fenced:
            s = slug(m.group(1))
            out.add(s if seen[s] == 0 else "%s-%d" % (s, seen[s]))
            seen[s] += 1
    return out


def links(text):
    return [(n, m) for n, line, fenced in split(text) if not fenced for m in LINK.findall(SPAN.sub("", line))]


def resolve(page, target, root):
    """(path, anchor) of a relative link, or None for an outside link."""
    if re.match(r"^[a-z][a-z0-9+.-]*:", target):
        return None
    path, _, anchor = target.partition("#")
    full = page if path == "" else os.path.normpath(os.path.join(os.path.dirname(page), path))
    return full, anchor


def check_links(page, root):
    errs = []
    for n, target in links(read(os.path.join(root, page))):
        r = resolve(page, target, root)
        if r is None:
            continue
        full, anchor = r
        disk = os.path.join(root, full)
        if not os.path.exists(disk):
            errs.append("%s:%d: the link target %s is not there" % (page, n, target))
        elif anchor and disk.endswith(".md") and anchor not in anchors(read(disk)):
            errs.append("%s:%d: the heading %s is not in %s" % (page, n, anchor, full))
    return errs


def cli_flags(root):
    """The long options of the CLI: literal `--x` in the sources, and clap field names.

    The sources are the CLI (`slicefs-cli`) and the file system that it runs
    (the library `slicefs`, which has the texts of the commands since plan 42.1-09).
    """
    src = os.path.join(root, "crates", "slicefs-cli", "src")
    flags = set()
    for lib in (src, os.path.join(root, "crates", "slicefs", "src")):
        for name in sorted(os.listdir(lib)) if os.path.isdir(lib) else []:
            if name.endswith(".rs"):
                flags.update(FLAG.findall(read(os.path.join(lib, name))))
    cli = os.path.join(src, "cli.rs")
    if os.path.exists(cli):
        want = False
        for line in read(cli).split("\n"):
            m = re.search(r'long\s*=\s*"([^"]+)"', line)
            if m:
                flags.add("--" + m.group(1))
            elif re.search(r"#\[arg\([^\]]*\blong\b", line):
                want = True
            f = re.match(r"^\s*(?:pub\s+)?(\w+)\s*:", line)
            if f and want:
                flags.add("--" + f.group(1).replace("_", "-"))
                want = False
    return flags


def check_page(page, root, stale=True):
    errs, text = [], read(os.path.join(root, page))
    lines = split(text)
    known = cli_flags(root)
    generated = False
    # The marker lines belong only to the commands page, as one begin line
    # and one end line after it: a marker elsewhere must not turn off the
    # stale-term rule for the rest of a page.
    begins = [n for n, line, _ in lines if line == COMMANDS_BEGIN]
    ends = [n for n, line, _ in lines if line == COMMANDS_END]
    if (begins or ends) and page != COMMANDS_PAGE:
        errs.append("%s: a commands marker line; only %s has the generated block" % (page, COMMANDS_PAGE))
    elif (begins or ends) and not (len(begins) == 1 and len(ends) == 1 and begins[0] < ends[0]):
        errs.append("%s: needs one begin marker line and one end marker line after it" % page)
    for n, line, fenced in lines:
        # The generated block of commands.md is program output: the program
        # itself prints `root set` (a refused command). No stale-term rule there.
        if line == COMMANDS_BEGIN and page == COMMANDS_PAGE:
            generated = True
        if re.search(r"/Users/|/home/[A-Za-z0-9_.-]+", line) or (not fenced and re.search(r"(?<![\w.])~/", line)):
            errs.append("%s:%d: a home path" % (page, n))
        if stale and not generated:
            window = line + "\n" + (lines[n][1] if n < len(lines) else "")
            for term, allow in STALE:
                if re.search(term, line) and not (allow and re.search(allow, window)):
                    errs.append("%s:%d: the stale term %s" % (page, n, term))
        for scan in [line] if fenced else SPAN.findall(line):
            errs += check_flags(page, n, scan, known)
        if line == COMMANDS_END:
            generated = False
    return errs + check_links(page, root)


def check_flags(page, n, scan, known):
    """The flags of one code line or span that are no option of slicefs."""
    errs = []
    for m in FLAG.finditer(scan):
        flag = m.group(0)
        if flag in known or flag in FLAGS_OTHER:
            continue
        commands = COMMAND.findall(scan[:m.start()])
        want = FLAGS_PROGRAM.get(flag)
        if want and commands and commands[-1] in (want if isinstance(want, tuple) else (want,)):
            continue
        errs.append("%s:%d: %s is no option of slicefs" % (page, n, flag))
    return errs


# The commands page (GUIDE-02): a hand-written top part and one block that is
# made from the `--help` text of each command path.
COMMANDS_PAGE = "docs/user/commands.md"
COMMANDS_BEGIN = "<!-- commands:begin generated by scripts/docs-check.py commands; do not edit -->"
COMMANDS_END = "<!-- commands:end -->"
HELP_WIDTH = 100
# A row: leading spaces, a first part of at most 40 characters with no run of
# two spaces, two or more spaces, then the description.
ROW = re.compile(r"^( +)(\S(?:\S| (?! ))*)(  +)(\S.*)$")


class CommandsError(Exception):
    pass


def run_help(binary, path):
    """The `--help` text of one command path, with a scrubbed environment."""
    words = path.split()
    with tempfile.TemporaryDirectory(prefix="docs-check-home-") as home:
        env = {"PATH": os.environ.get("PATH") or "/usr/bin:/bin", "LC_ALL": "C", "HOME": home}
        try:
            p = subprocess.run([binary] + words + ["--help"], env=env, stdin=subprocess.DEVNULL,
                               capture_output=True, text=True, timeout=30)
        except subprocess.TimeoutExpired:
            raise CommandsError("slicefs %s --help: no end after 30 s" % path)
        except OSError as e:
            raise CommandsError("slicefs %s --help: %s" % (path, e))
    if p.returncode != 0 or p.stderr:
        raise CommandsError("slicefs %s --help: exit %d, stderr %r" % (path, p.returncode, p.stderr[:200]))
    return p.stdout


def subcommands(text):
    """The names of the `Commands:` section of a raw help text, without `help`."""
    out, inside = [], False
    for line in text.split("\n"):
        if line.rstrip() == "Commands:":
            inside = True
        elif inside and not line.strip():
            break
        elif inside:
            name = line.split()[0]
            if name != "help":
                out.append(name)
    return out


def command_paths(binary):
    """Every command path in pre-order: the top level (""), then the listed order.

    Discovery reads the raw help text (not the wrapped one).
    """
    paths = []

    def walk(path):
        if len(paths) >= 200:
            raise CommandsError("more than 200 command paths")
        if len(path.split()) > 4:
            raise CommandsError("slicefs %s: more than 4 command words" % path)
        paths.append(path)
        for name in subcommands(run_help(binary, path)):
            walk((path + " " + name).strip())

    walk("")
    return paths


def wrap_help_line(line, in_commands=False):
    """One help line: no trailing whitespace, wrapped at 100 columns."""
    line = line.rstrip()
    if len(line) <= HELP_WIDTH:
        return [line]
    m = ROW.match(line)
    if m and len(m.group(2)) <= 40 and (in_commands or m.group(2)[0] in "-<"):
        indent = len(m.group(1)) + len(m.group(2)) + len(m.group(3))
    else:
        text = line.lstrip()
        indent = len(line) - len(text) + (2 if text.startswith("- ") else 0)
    return textwrap.wrap(line, width=HELP_WIDTH, subsequent_indent=" " * indent,
                         break_long_words=False, break_on_hyphens=False)


def render_help(text):
    out, in_commands = [], False
    for line in text.rstrip().split("\n"):
        if line.startswith("```"):
            raise CommandsError("a help line starts with ``` and would end the fence: %r" % line)
        if line.rstrip() == "Commands:":
            in_commands = True
        elif not line.strip():
            in_commands = False
        out += wrap_help_line(line, in_commands and line.rstrip() != "Commands:")
    return out


def render_block(binary):
    """The lines between the two marker lines: a pure function of the help texts."""
    out = [""]
    for path in command_paths(binary):
        out += [("## slicefs " + path).rstrip(), "", "```text"] + render_help(run_help(binary, path)) + ["```", ""]
    return out


def check_commands(root, binary, write):
    page = os.path.join(root, COMMANDS_PAGE)
    if os.path.basename(binary) != "slicefs":
        return ["the file name of %s is not slicefs (the Usage lines show it)" % binary]
    if not os.path.isfile(page):
        return ["%s is not there" % COMMANDS_PAGE]
    lines = read(page).split("\n")
    begins = [i for i, line in enumerate(lines) if line == COMMANDS_BEGIN]
    ends = [i for i, line in enumerate(lines) if line == COMMANDS_END]
    if len(begins) != 1 or len(ends) != 1 or ends[0] < begins[0]:
        return ["%s: needs one begin marker line and one end marker line after it" % COMMANDS_PAGE]
    b, e = begins[0], ends[0]
    try:
        block = render_block(os.path.abspath(binary))
    except CommandsError as err:
        return ["%s" % err]
    if write:
        with open(page, "w", encoding="utf-8") as f:
            f.write("\n".join(lines[:b + 1] + block + lines[e:]))
        print("wrote %s: %d command paths" % (COMMANDS_PAGE, sum(1 for x in block if x.startswith("## slicefs"))))
        return []
    current = lines[b + 1:e]
    if current == block:
        return []
    diff = list(difflib.unified_diff(current, block, COMMANDS_PAGE, "%s --help" % binary, lineterm=""))
    print("\n".join(diff[:80]))
    if len(diff) > 80:
        print("... (%d more diff lines)" % (len(diff) - 80))
    print("regenerate: python3 -I scripts/docs-check.py commands --write %s" % binary)
    return ["%s is not equal to the --help text of %s" % (COMMANDS_PAGE, binary)]


def check_index(root):
    """The guide index: the pages table of docs/user/README.md is complete (GUIDE-05).

    (1) each relative .md link of the section `## The pages` resolves to a file;
    (2) each docs/user/*.md other than README.md is linked from that section;
    (3) README.md has a link that resolves to docs/user/README.md.
    """
    index = "docs/user/README.md"
    if not os.path.isfile(os.path.join(root, index)):
        return ["%s is not there" % index]
    errs, section, inside = [], [], False
    for n, line, fenced in split(read(os.path.join(root, index))):
        if not fenced and re.match(r"^## ", line):
            inside = line.strip() == "## The pages"
        elif inside:
            section.append(line)
    if not section:
        errs.append("%s: no section `## The pages`" % index)
    listed = set()
    for _, target in links("\n".join(section)):
        r = resolve(index, target, root)
        if r is None or not r[0].endswith(".md"):
            continue
        if not os.path.isfile(os.path.join(root, r[0])):
            errs.append("%s: the pages table links %s, which is not there" % (index, target))
        listed.add(r[0])
    pages = os.path.join(root, "docs", "user")
    for name in sorted(os.listdir(pages)):
        page = "docs/user/" + name
        if name.endswith(".md") and name != "README.md" and page not in listed:
            errs.append("%s is not in the pages table of %s" % (page, index))
    readme = os.path.join(root, "README.md")
    if not os.path.isfile(readme) or not any(
            (r := resolve("README.md", t, root)) and r[0] == index for _, t in links(read(readme))):
        errs.append("README.md has no link to %s" % index)
    return errs


CONTINUATION = re.compile(r"\\\n[ \t]*")


def source_text(path):
    """The text of a source file with each string continuation joined, and the cut offsets.

    A Rust string literal goes on to the next line after a `\\` at the end of
    a line; the spaces at the start of the next line are not in the string.
    So `\\`, the newline and those spaces are removed. `cuts` holds the offset
    of each removal in the joined text (for the line number of a match).
    """
    raw, out, cuts, last = read(path), [], [], 0
    for m in CONTINUATION.finditer(raw):
        out.append(raw[last:m.start()])
        cuts.append(sum(len(x) for x in out))
        last = m.end()
    out.append(raw[last:])
    return "".join(out), cuts


def line_at(text, cuts, offset):
    """The line number in the file of an offset in the joined text."""
    return text.count("\n", 0, offset) + 1 + sum(1 for c in cuts if c <= offset)


def fact_rows(summary):
    text = read(summary)
    m = re.search(r"^## Fact check\s*$(.*?)(?=^## |\Z)", text, re.S | re.M)
    rows = []
    for line in (m.group(1) if m else "").split("\n"):
        # A cell can hold `\|` (a literal |); split only at the other |.
        cells = [c.strip().replace("\\|", "|") for c in re.split(r"(?<!\\)\|", line.strip().strip("|"))]
        if len(cells) in (5, 6) and not set(cells[0]) <= set("-: ") and cells[0] != "id":
            rows.append(cells + [""] * (6 - len(cells)))
    return rows


# A placeholder of a format! literal: `{}`, `{name}`, `{:?}`. Placeholders
# joined by dots (`{}.{}.{}`, a version) are one value.
PLACEHOLDER = re.compile(r"\{[^{}]*\}(?:\.\{[^{}]*\})*")
# A placeholder on the page: a word in angle brackets, also in [ ] (a list).
PAGE_HOLE = r"\[?<[^<>\n]+>\]?"
QUOTE_INFO = ("text",)
OTHER_INFO = ("sh", "console")


def quote_values(cell, by_id):
    """The values of the quote cell `quoted: V (ROW), ...`, or an error text."""
    rest = cell[len("quoted"):].strip()
    if not rest:
        return [], None
    if not rest.startswith(":"):
        return None, "the quote cell %r is not `quoted` or `quoted: VALUE (ROW), ...`" % cell
    values = []
    for item in rest[1:].split(", "):
        m = re.match(r"^(.+) \((\w+)\)$", item.strip())
        if not m:
            return None, "the value %r is not `VALUE (ROW)`" % item
        value, rid = m.group(1), m.group(2)
        src = by_id.get(rid)
        if src is None:
            return None, "the value %r names the row %s, which is not in the table" % (value, rid)
        if not re.search(r"(?<![\w.])%s(?![\w.])" % re.escape(value), src[4].strip("`")):
            return None, "the value %r is not in the token of row %s" % (value, rid)
        values.append(value)
    return values, None


def quote_regex(token, values):
    """A regex for the page text of a message: each placeholder is a page
    placeholder (`<store>`) or one of `values`; the rest is literal. The Rust
    escapes `\\n` and `\\"` of the literal become a newline and a quote mark."""
    literal = token.strip("`").replace("\\n", "\n").replace('\\"', '"')
    hole = "(?:%s)" % "|".join([PAGE_HOLE] + [re.escape(v) for v in values])
    return re.compile(hole.join(re.escape(part) for part in PLACEHOLDER.split(literal)))


def fences(text):
    """The fenced blocks of a page: (line number, info word, lines).

    A fence opens with 3 or more backticks or tildes and any info text; it
    closes only with the same character, at least as many of them, and
    nothing else on the line.
    """
    out, cur = [], None
    for n, line in enumerate(text.split("\n"), 1):
        if cur is None:
            m = re.match(r"^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)", line)
            if m:
                cur = (n, m.group(2), m.group(1), [])
        elif re.match(r"^ {0,3}(%s+)\s*$" % re.escape(cur[2][0]), line) and \
                len(line.strip()) >= len(cur[2]):
            out.append((cur[0], cur[1], cur[3]))
            cur = None
        else:
            cur[3].append(line.rstrip())
    if cur is not None:
        raise ValueError("line %d: the fence does not close" % cur[0])
    return out


def check_quotes(page, text, mine, by_id):
    """Each `text` block of the page is a quoted row, word for word, and each
    quoted row has a block on the page."""
    errs, quoted = [], []
    if not any(row[5].startswith("quoted") for row in mine):
        # A page with facts in prose only. A `text` block there would be a
        # quote that nothing compares: a table with no column quote must not
        # turn the comparison off.
        try:
            texts = [n for n, info, _ in fences(text) if info in QUOTE_INFO]
        except ValueError as e:
            return ["%s: %s" % (page, e)]
        return ["%s:%d: a `text` block (a quoted message), but the fact table has no quoted row" % (page, n)
                for n in texts]
    for row in mine:
        if not row[5].startswith("quoted"):
            continue
        values, err = quote_values(row[5], by_id)
        if err:
            errs.append("row %s: %s" % (row[0], err))
        else:
            quoted.append((row[0], quote_regex(row[4], values)))
    try:
        blocks = fences(text)
    except ValueError as e:
        return errs + ["%s: %s" % (page, e)]
    seen = set()
    for n, info, lines in blocks:
        if info in OTHER_INFO:
            continue
        if info not in QUOTE_INFO:
            errs.append("%s:%d: the fence info %r is not known to the facts check (%s)" % (
                page, n, info, ", ".join(QUOTE_INFO + OTHER_INFO)))
            continue
        block = "\n".join(lines).strip("\n")
        hits = [rid for rid, rx in quoted if rx.fullmatch(block)]
        if not hits:
            errs.append("%s:%d: the quoted message %r matches no quoted row" % (page, n, block[:80]))
        seen.update(hits)
    for rid, _ in quoted:
        if rid not in seen:
            errs.append("row %s: the page has no `text` block with this message" % rid)
    return errs


def check_facts(summary, pages, root):
    errs, rows = [], fact_rows(summary)
    by_id = {r[0]: r for r in rows}
    for rid, page, claim, source, token, _ in rows:
        m = re.match(r"^(.+?):(\d+)$", source.strip("`"))
        if not m:
            errs.append("row %s: the source %s is not path:line" % (rid, source))
            continue
        path, line = m.group(1), int(m.group(2))
        disk = os.path.join(root, path)
        if not os.path.isfile(disk):
            errs.append("row %s: %s is not a file" % (rid, path))
            continue
        # The token is found by its text in the whole file, not at the cited
        # line: an unrelated change above the line must not fail the check.
        # It must occur once, so that a second copy of the text elsewhere
        # cannot pass. The line number is a hint for people only.
        text, cuts = source_text(disk)
        tok = token.strip("`")
        count = text.count(tok)
        if count == 0:
            errs.append("row %s: %s does not hold the token %s" % (rid, path, token))
        elif count > 1:
            errs.append("row %s: the token occurs %d times in %s; make it longer, so that it occurs once" % (rid, count, path))
        else:
            at = line_at(text, cuts, text.index(tok))
            if abs(at - line) > 2:
                print("NOTE row %s: the token is at %s:%d, the table says line %d" % (rid, path, at, line))
    for page in pages:
        mine = [r for r in rows if page.endswith(r[1].strip("`")) or r[1].strip("`").endswith(page)]
        print("%s: %d fact rows" % (page, len(mine)))
        if len(mine) < 3:
            errs.append("%s: fewer than 3 fact rows" % page)
        cells = "\n".join(" ".join(r[2:]) for r in mine)
        errs += check_quotes(page, read(os.path.join(root, page)), mine, by_id)
        for n, line, fenced in split(read(os.path.join(root, page))):
            if fenced:
                continue
            for span in SPAN.findall(line):
                keys = FLAG.findall(span)
                if re.match(r"^(crates|docs|scripts)/", span):
                    keys.append(span.split()[0])
                if "::" in span and re.match(r"^[\w:]+$", span):
                    keys.append(span)
                for key in keys:
                    if key not in cells:
                        errs.append("%s:%d: %s has no fact row" % (page, n, key))
    return errs


def facts_of(text):
    lines = split(text)
    prose = "\n".join(line for _, line, fenced in lines if not fenced)
    spans = set(SPAN.findall(prose))
    targets = set(LINK.findall(prose))
    bare = LINK.sub("", SPAN.sub("", prose))
    numbers = collections.Counter(NUMBER.findall(bare))
    blocks, cur = [], None
    for _, line, fenced in lines:
        if fenced and FENCE.match(line):
            if cur is None:
                cur = []
            else:
                blocks.append(cur)
                cur = None
        elif fenced and cur is not None:
            cur.append(line)
    return spans, targets, numbers, blocks


def check_same(draft, final):
    ds, dt, dn, db = facts_of(read(draft))
    fs, ft, fn, fb = facts_of(read(final))
    errs = ["span lost: %s" % s for s in sorted(ds - fs)]
    errs += ["link target lost: %s" % t for t in sorted(dt - ft)]
    errs += ["number changed or lost: %s (draft %d, final %d)" % (k, v, fn[k]) for k, v in sorted(dn.items()) if fn[k] < v]
    if db != fb:
        errs.append("the fenced blocks are not the same sequence")
    return errs


def md_files(root):
    out = ["README.md"] if os.path.exists(os.path.join(root, "README.md")) else []
    for base, _, names in os.walk(os.path.join(root, "docs")):
        out += [os.path.relpath(os.path.join(base, n), root) for n in sorted(names) if n.endswith(".md")]
    return out


def check_inbound(pages, root):
    errs = []
    for src in md_files(root):
        for n, target in links(read(os.path.join(root, src))):
            r = resolve(src, target, root)
            if r and r[0] in pages:
                full, anchor = r
                if anchor and anchor not in anchors(read(os.path.join(root, full))):
                    errs.append("%s:%d: the heading %s is not in %s" % (src, n, anchor, full))
    return errs


def changed_pages(root, base, head=None):
    names = set()
    cmds = [["git", "diff", "--name-only", base + "..." + (head or "HEAD")]]
    if head is None:
        cmds.append(["git", "status", "--porcelain", "-uall"])
    for cmd in cmds:
        out = subprocess.run(cmd, cwd=root, capture_output=True, text=True, check=True).stdout
        for line in out.splitlines():
            names.add(line[3:].split(" -> ")[-1].strip() if cmd[1] == "status" else line.strip())
    return sorted(n for n in names if n.endswith(".md") and (n == "README.md" or n.startswith("docs/")))


def check_summary(summary, base, root, head=None):
    text = read(summary)
    m = re.search(r"^## af:plain\s*$(.*?)(?=^## |\Z)", text, re.S | re.M)
    table = {}
    for line in (m.group(1) if m else "").split("\n"):
        cells = [c.strip().strip("`") for c in line.strip().strip("|").split("|")]
        if len(cells) == 4 and cells[0] not in ("file", "") and not set(cells[0]) <= set("-: "):
            table[cells[0]] = cells[1:]
    errs = []
    for page in changed_pages(root, base, head):
        row = table.get(page)
        if row is None:
            errs.append("%s changed and has no row in the af:plain table" % page)
        elif row[0] != "link-only" and (row[1] != "yes" or row[2] != "ok"):
            errs.append("%s (%s) needs af:plain yes and same-facts ok" % (page, row[0]))
    return errs


def report_stale(pages, root):
    for page in pages:
        text = read(os.path.join(root, page))
        count = sum(len(re.findall(t, text)) for t, _ in STALE) + sum(len(re.findall(t, text)) for t in LATER)
        print("%s: %d lines of text" % (page, len(text.split("\n"))), "stale or later terms: %d" % count)


def selftest():
    failed = []

    def expect(name, errs, want):
        if bool(errs) != want:
            failed.append("%s: %s" % (name, errs))

    with tempfile.TemporaryDirectory() as root:
        os.makedirs(os.path.join(root, "crates/slicefs-cli/src"))
        os.makedirs(os.path.join(root, "docs"))
        code = "#[arg(long)]\n    pub local_dir: Option<String>,\n    let x = \"--force\";\nline4\nline5\nTOKEN here\nline7\n"
        with open(os.path.join(root, "crates/slicefs-cli/src/cli.rs"), "w") as f:
            f.write(code)

        def write(name, text):
            with open(os.path.join(root, name), "w") as f:
                f.write(text)

        good = "# Top\n\nText with `--local-dir` and `--force`.\n\n[self](#top) [other](b.md#sub)\n"
        write("docs/a.md", good)
        write("docs/b.md", "# B\n\n## Sub\n")
        expect("a good page", check_page("docs/a.md", root), False)
        write("docs/a.md", good + "see /Users/x/y\n")
        expect("a home path", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "[x](missing.md)\n")
        expect("a missing file", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "[x](b.md#nope)\n")
        expect("a missing heading", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "the registry of refs\n")
        expect("a stale term", check_page("docs/a.md", root), True)
        expect("a stale term, no-stale", check_page("docs/a.md", root, stale=False), False)
        write("docs/a.md", good + "There is no default branch.\n`root set` is refused.\n")
        expect("an allowed stale line", check_page("docs/a.md", root), False)
        os.makedirs(os.path.join(root, "docs/user"), exist_ok=True)
        write(COMMANDS_PAGE, good.replace("b.md", "../b.md") + "%s\n```text\n  slicefs root set NAME KEY\n```\n%s\n" % (COMMANDS_BEGIN, COMMANDS_END))
        expect("a stale term in the generated block", check_page(COMMANDS_PAGE, root), False)
        write(COMMANDS_PAGE, good.replace("b.md", "../b.md") + "%s\n%s\nUse root set here.\n" % (COMMANDS_BEGIN, COMMANDS_END))
        expect("a stale term after the generated block", check_page(COMMANDS_PAGE, root), True)
        write(COMMANDS_PAGE, good.replace("b.md", "../b.md") + "%s\nUse root set here.\n" % COMMANDS_BEGIN)
        expect("a begin marker with no end marker", check_page(COMMANDS_PAGE, root), True)
        os.unlink(os.path.join(root, COMMANDS_PAGE))
        write("docs/a.md", good + "%s\n```text\n  slicefs root set NAME KEY\n```\n%s\n" % (COMMANDS_BEGIN, COMMANDS_END))
        expect("a marker on a page that is not the commands page", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "`--nonsense` is wrong\n")
        expect("an unknown flag", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "```sh\n# --nonsense\n```\n")
        expect("an unknown flag in a block", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "`slicefs root list --format json`\n")
        expect("a gh flag on a slicefs line", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "Use `--dir` here.\n")
        expect("a gh flag with no program", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "`gh release list` and `--format json`\n")
        expect("a gh flag in another span", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "```sh\ndocker run --rm img slicefs mount --hostname h /m\n```\n")
        expect("a docker flag after slicefs", check_page("docs/a.md", root), True)
        write("docs/a.md", good + "```sh\n"
              "timeout 120 gh attestation verify x.tar.gz -R o/slicefs --format json > a.json\n"
              "gh release download v1 -R o/slicefs --pattern x --dir d\n"
              "tar -xzf x.tar.gz --strip-components 1\n"
              "timeout 600 docker run --rm --hostname h -v \"$R/scripts/docker-linux-test\":/dk:ro"
              " slicefs-fusetest unshare -m --propagation private bash\n```\n")
        expect("other-program flags on their own lines", check_page("docs/a.md", root), False)
        write("docs/a.md", good)

        write("S.md", "## Fact check\n\n| id | page | claim | source | token |\n|---|---|---|---|---|\n"
              "| 1 | docs/a.md | c | crates/slicefs-cli/src/cli.rs:7 | TOKEN |\n"
              "| 2 | docs/a.md | `--local-dir` | crates/slicefs-cli/src/cli.rs:1 | arg(long) |\n"
              "| 3 | docs/a.md | `--force` | crates/slicefs-cli/src/cli.rs:3 | --force |\n")
        expect("good facts", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), False)
        good_rows = read(os.path.join(root, "S.md"))
        # The line number is a hint: a moved token only prints a note.
        write("S.md", good_rows.replace("cli.rs:7", "cli.rs:20"))
        expect("a cited line out of range (a note only)", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), False)
        write("S.md", good_rows.replace("cli.rs:7", "cli.rs:1"))
        expect("a token far from the line (a note only)", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), False)
        write("S.md", good_rows.replace("| TOKEN |", "| TOKEN there |"))
        expect("a token that is not in the file", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), True)
        write("S.md", good_rows.replace("| TOKEN |", "| line |"))
        expect("a token that occurs two or more times", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), True)
        with open(os.path.join(root, "crates/slicefs-cli/src/m.rs"), "w") as f:
            f.write('fn m() {\n    format!("first part, \\\n             second part {}")\n}\n')
        write("S.md", good_rows + "| 4 | docs/a.md | c | crates/slicefs-cli/src/m.rs:2 | first part, second part {} |\n")
        expect("a token across a string continuation", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), False)
        write("S.md", good_rows)
        # Quoted messages (CR-01): each `text` block equals a quoted row.
        with open(os.path.join(root, "crates/slicefs-cli/src/q.rs"), "w") as f:
            f.write('const N: u32 = 11;\nfn q() {\n    format!("{store}: format {n} is old; this reads format {known}. \\\n'
                    '             Copy the files out.")\n}\nfn r() { format!("Try: umount -l {mp}") }\n')
        quote_rows = good_rows.replace("| id | page | claim | source | token |\n|---|---|---|---|---|\n",
                                       "| id | page | claim | source | token | quote |\n|---|---|---|---|---|---|\n") + (
            "| Q1 | docs/a.md | c | crates/slicefs-cli/src/q.rs:3 | {store}: format {n} is old; this reads format {known}. "
            "Copy the files out. | quoted: 11 (Q2) |\n"
            "| Q2 | docs/a.md | c | crates/slicefs-cli/src/q.rs:1 | const N: u32 = 11; | |\n"
            "| Q3 | docs/a.md | c | crates/slicefs-cli/src/q.rs:6 | Try: umount -l {mp} | quoted |\n")
        write("S.md", quote_rows)
        quote_page = good + ("\n```text\n<store>: format <n> is old; this reads format 11. Copy the files out.\n```\n"
                             "\n```text\nTry: umount -l <mountpoint>\n```\n\n```sh\nls\n```\n")
        facts = lambda: check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root)  # noqa: E731
        write("docs/a.md", quote_page)
        expect("quoted messages that match", facts(), False)
        write("docs/a.md", quote_page.replace("umount -l", "rm -rf"))
        expect("a changed word in a quoted message", facts(), True)
        write("docs/a.md", quote_page.replace("reads format 11", "reads format 9"))
        expect("a value that no row gives", facts(), True)
        write("docs/a.md", quote_page.replace("```text\nTry", "```sh\nTry"))
        expect("a quoted row with no block on the page", facts(), True)
        write("docs/a.md", quote_page.replace("```text\nTry", "```txt\nTry"))
        expect("a fence info that the check does not know", facts(), True)
        write("docs/a.md", quote_page + "\n```text\nsome other message\n```\n")
        expect("a block that matches no row", facts(), True)
        write("S.md", good_rows)  # five columns: no quoted row
        write("docs/a.md", quote_page)
        expect("text blocks with a table that has no quoted row", facts(), True)
        write("S.md", quote_rows.replace("quoted: 11 (Q2)", "quoted: 12 (Q2)"))
        write("docs/a.md", quote_page.replace("reads format 11", "reads format 12"))
        expect("a value that is not in the token of its row", facts(), True)
        write("S.md", good_rows)
        write("docs/a.md", good)
        write("S.md", "## Fact check\n\n| id | page | claim | source | token |\n|---|---|---|---|---|\n"
              "| 1 | docs/a.md | c | crates/slicefs-cli/src/cli.rs:7 | TOKEN |\n")
        expect("too few rows", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), True)
        write("S.md", "## Fact check\n\n| id | page | claim | source | token |\n|---|---|---|---|---|\n"
              + "".join("| %d | docs/a.md | c | crates/slicefs-cli/src/cli.rs:7 | TOKEN |\n" % i for i in range(3)))
        expect("a flag with no row", check_facts(os.path.join(root, "S.md"), ["docs/a.md"], root), True)

        write("draft.md", "# T\n\nIt waits `15 min` for 24 h. [x](b.md)\n\n```\nline one\nline two\n```\n")
        write("final.md", "# T\n\nIt waits for 24 h, and `15 min` is the time. [x](b.md) Also `extra`.\n\n```\nline one\nline two\n```\n")
        expect("same facts", check_same(os.path.join(root, "draft.md"), os.path.join(root, "final.md")), False)
        write("final.md", read(os.path.join(root, "final.md")).replace("24 h", "25 h"))
        expect("a number changed", check_same(os.path.join(root, "draft.md"), os.path.join(root, "final.md")), True)
        write("final.md", read(os.path.join(root, "final.md")).replace("`15 min`", "15 min"))
        expect("a span lost", check_same(os.path.join(root, "draft.md"), os.path.join(root, "final.md")), True)
        write("final.md", "# T\n\nIt waits `15 min` for 24 h. [x](b.md)\n\n```\nline one\nline 2\n```\n")
        expect("a code line changed", check_same(os.path.join(root, "draft.md"), os.path.join(root, "final.md")), True)

        write("docs/c.md", "# C\n\n[a](a.md#top) [b](b.md#nope)\n")
        expect("an inbound link", check_inbound({"docs/b.md"}, root), True)
        expect("inbound, nothing broken", check_inbound({"docs/a.md"}, root), False)
        write("README.md", "# R\n")
        subprocess.run(["git", "init", "-q"], cwd=root, check=True)
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "i"], cwd=root, check=True)
        write("sum.md", "## af:plain\n\n| file | kind | af:plain | same-facts |\n|---|---|---|---|\n| docs/a.md | new | yes | ok |\n")
        expect("a row for a changed page", [e for e in check_summary(os.path.join(root, "sum.md"), "HEAD", root) if "a.md" in e], False)
        expect("a page with no row", [e for e in check_summary(os.path.join(root, "sum.md"), "HEAD", root) if "b.md" in e], True)
        # summary SUMMARY BASE HEAD: the pages of BASE...HEAD only, no git status.
        git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]
        subprocess.run(git + ["add", "docs/b.md"], cwd=root, check=True)
        subprocess.run(git + ["commit", "-q", "-m", "b"], cwd=root, check=True)
        in_range = check_summary(os.path.join(root, "sum.md"), "HEAD~1", root, "HEAD")
        expect("a range page with no row", [e for e in in_range if "b.md" in e], True)
        expect("an untracked page outside the range", [e for e in in_range if "b.md" not in e], False)
        write("sum.md", read(os.path.join(root, "sum.md")) + "| docs/b.md | link-only | n/a | n/a |\n")
        expect("a range with all rows", check_summary(os.path.join(root, "sum.md"), "HEAD~1", root, "HEAD"), False)
    # commands: a fake `slicefs` with a top level, one command and `help`.
    with tempfile.TemporaryDirectory() as root:
        os.makedirs(os.path.join(root, "docs/user"))
        os.makedirs(os.path.join(root, "bin"))
        fake = os.path.join(root, "bin", "slicefs")
        long_opt = "      --long <X>  " + " ".join(["word"] * 30)
        with open(fake, "w") as f:
            f.write("#!/bin/sh\ncase \"$1\" in\n"
                    "  --help) printf 'Top help\\n\\nCommands:\\n  report  Print facts\\n"
                    "  help    Print this message\\n\\nOptions:\\n%s   \\n' ;;\n"
                    "  report) printf 'Report help\\n\\nUsage: slicefs report <STORE>\\n' ;;\n"
                    "  *) exit 1 ;;\nesac\n" % long_opt)
        os.chmod(fake, 0o755)
        page = os.path.join(root, COMMANDS_PAGE)
        with open(page, "w") as f:
            f.write("# C\n\nText.\n\n%s\n%s\n" % (COMMANDS_BEGIN, COMMANDS_END))
        with open(os.devnull, "w") as null, contextlib.redirect_stdout(null):
            expect("commands write", check_commands(root, fake, True), False)
            expect("commands check after write", check_commands(root, fake, False), False)
            good_page = read(page)
            with open(page, "w") as f:
                f.write(good_page.replace("Report help", "Report help!"))
            expect("a changed line in the block", check_commands(root, fake, False), True)
            with open(page, "w") as f:
                f.write(good_page.replace(COMMANDS_END + "\n", ""))
            expect("a page with no end marker", check_commands(root, fake, False), True)
            with open(page, "w") as f:
                f.write(good_page)
            with open(fake, "w") as f:
                f.write("#!/bin/sh\nexit 1\n")
            expect("a binary that exits 1", check_commands(root, fake, False), True)
        if any(len(x) > HELP_WIDTH for x in good_page.split("\n")):
            failed.append("commands: a block line over %d characters" % HELP_WIDTH)
        opt = wrap_help_line(long_opt + "   ")
        if not (len(opt) > 1 and all(len(x) <= HELP_WIDTH for x in opt) and opt[1].startswith(" " * 18 + "word")
                and not opt[1].startswith(" " * 19)):
            failed.append("wrap of an option row: %r" % opt)
        cmd = wrap_help_line("  list    " + " ".join(["column"] * 20), True)
        if not (len(cmd) > 1 and cmd[1].startswith(" " * 10 + "column") and not cmd[1].startswith(" " * 11)):
            failed.append("wrap of a Commands row: %r" % cmd)
        plain = wrap_help_line("    " + " ".join(["text"] * 30))
        if not (len(plain) > 1 and plain[1].startswith(" " * 4 + "text") and not plain[1].startswith(" " * 5)):
            failed.append("wrap of a plain line: %r" % plain)
        dash = wrap_help_line("    - " + " ".join(["text"] * 30))
        if not (len(dash) > 1 and dash[1].startswith(" " * 6 + "text") and not dash[1].startswith(" " * 7)):
            failed.append("wrap of a list line: %r" % dash)
        expect("a binary not named slicefs", check_commands(root, os.path.join(root, "bin"), False), True)
    # index: the pages table of the guide.
    with tempfile.TemporaryDirectory() as root:
        os.makedirs(os.path.join(root, "docs/user"))

        def put(name, text):
            with open(os.path.join(root, name), "w") as f:
                f.write(text)

        table = "# G\n\n## The pages\n\n| Page | What |\n|---|---|\n| [A](a.md) | a |\n| This page | x |\n\n## Words\n\n[B](b.md)\n"
        put("docs/user/README.md", table + "")
        put("docs/user/a.md", "# A\n")
        put("README.md", "# R\n\n[guide](docs/user/README.md)\n")
        expect("a good index", check_index(root), False)
        put("docs/user/README.md", table.replace("| [A](a.md) | a |", "| [A](a.md) | a |\n| [C](c.md) | c |"))
        expect("a listed page that is not there", check_index(root), True)
        put("docs/user/README.md", table)
        put("docs/user/b.md", "# B\n")
        expect("a page that is not listed (a link outside the table does not count)", check_index(root), True)
        os.unlink(os.path.join(root, "docs/user/b.md"))
        put("README.md", "# R\n\n[guide](docs/user/)\n")
        expect("a README with no link to the guide index", check_index(root), True)
    # Too few arguments: the usage and exit 2, not a traceback.
    with open(os.devnull, "w") as null, contextlib.redirect_stdout(null):
        for argv in (["summary"], ["facts"], ["same-facts"], ["same-facts", "draft.md"],
                     ["commands"], ["commands", "--write"]):
            code = main(["docs-check.py"] + argv)
            if code != 2:
                failed.append("%s with too few arguments: exit %s, not 2" % (" ".join(argv), code))
    if failed:
        print("SELFTEST FAILED")
        print("\n".join(failed))
        return 1
    print("SELFTEST ok")
    return 0


def main(argv):
    root = os.getcwd()
    if len(argv) < 2:
        print(__doc__)
        return 2
    mode, rest = argv[1], argv[2:]
    if mode == "selftest":
        return selftest()
    if len(rest) < {"facts": 1, "same-facts": 2, "summary": 1}.get(mode, 0) or (
            mode == "commands" and len([a for a in rest if a != "--write"]) != 1):
        print(__doc__)
        return 2
    if mode == "pages":
        stale = "--no-stale" not in rest
        errs = [e for p in rest if p != "--no-stale" for e in check_page(p, root, stale)]
    elif mode == "facts":
        errs = check_facts(rest[0], rest[1:], root)
    elif mode == "same-facts":
        errs = check_same(rest[0], rest[1])
    elif mode == "inbound":
        errs = check_inbound(set(rest), root)
    elif mode == "summary":
        base = rest[1] if len(rest) > 1 else "origin/develop"
        errs = check_summary(rest[0], base, root, rest[2] if len(rest) > 2 else None)
    elif mode == "stale":
        report_stale(rest, root)
        return 0
    elif mode == "index":
        errs = check_index(root)
    elif mode == "commands":
        write = "--write" in rest
        errs = check_commands(root, [a for a in rest if a != "--write"][0], write)
    else:
        print(__doc__)
        return 2
    for e in errs:
        print("FAIL " + e)
    print("%s: %s" % (mode, "FAILED (%d)" % len(errs) if errs else "ok"))
    return 1 if errs else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
