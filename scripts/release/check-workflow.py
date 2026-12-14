#!/usr/bin/env python3
# self-test: offline
"""Structure rules of .github/workflows/release.yml and the release-*.yml files it calls.

  python3 -I scripts/release/check-workflow.py [FILE]   check FILE (default .github/workflows/release.yml)
  python3 -I scripts/release/check-workflow.py --self-test

Rules (the owner rule: only one job can write, and only a release from main reaches it):
  R1  top-level permissions is exactly contents: read, in each file
  R2  only jobs draft, tag, publish may have contents: write; only the push job image-push may
      have packages: write (and no other write permission); only a job attest may have another
      write permission (exactly id-token and attestations); no job of a release-*.yml has one
  R3  the if of each write job (draft, tag, publish, image-push) is exactly
      needs.plan.outputs.release == 'true' (no status function)
  R4  draft needs every non-write job; tag needs those and draft; publish needs those, draft and
      tag; image-push needs those, draft, tag and publish
  R5  a job attest has an if that names needs.plan.outputs.full == 'true'
  R6  input mode is a choice of exactly dry-run and release, default dry-run; input version is not required
  R7  no ${{ inside a run: block (inputs reach the shell through env:)
  R8  every uses: ./.github/workflows/X names a file that exists and has workflow_call
  R9  the concurrency group contains github.event_name
  R10 the pull_request paths contain scripts/release/** and .github/workflows/release*.yml
  R11 no other .yml or .yaml file in the folder of FILE (except the release-*.yml files that
      FILE calls, which R1, R2 and R7 check) has a write permission. Each file is parsed with
      the parser below, and the parsed permissions (top level and each job) must be on an
      allow list: a mapping with only read or none values, an empty mapping, or read-all.
      Any other value fails (write, write-all, an escaped or other unknown value, an empty
      permissions key). It fails closed: a file that the parser cannot read (a flow mapping,
      a value on the next line, an anchor, an escaped key) also fails. With the app bypass
      of the tag ruleset (owner, Q-2 option a), this keeps the tag write in release.yml only.
  R12 every uses: step of a write job (draft, tag, publish, image-push) names a first-party
      actions/<name>@<ref> action, and no write job calls a workflow

It reads the constrained YAML of these files (block mappings and lists, flow lists of plain
words, block scalars, the empty flow mapping {}). It refuses tabs, anchors, aliases, tags, flow mappings, keys with a
backslash escape, Permissions/Jobs/Steps/Uses keys that are not lower case, a byte order mark, and
the line breaks CR (alone), U+0085, U+2028 and U+2029 with exit 2 (in an R11 file: an R11 failure).
Python 3 standard library only.

Output: "WORKFLOW ok jobs=<n> write=<names>", or one "WORKFLOW FAILED: <rule> <job>: <why>"
line per break (exit 1). Exit 2: the file is outside the supported YAML.
"""
import os
import re
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))


class Unsupported(Exception):
    """The file uses YAML outside the supported subset (exit 2)."""


# Keys that the rules read. A key such as "Permissions" is refused, so that no rule misses it.
STRUCT_KEYS = ("permissions", "jobs", "steps", "uses")


class Parser:
    """A parser for the constrained YAML of the workflow files."""

    # Characters that another YAML reader can read as a line break or a byte order mark,
    # but that this parser reads as text. A key behind one of them could hide from the rules.
    ODD = {"\ufeff": "byte order mark", "\u2028": "line separator", "\u2029": "paragraph separator",
           "\x85": "next line (U+0085)", "\r": "carriage return that is not part of CR LF"}

    def __init__(self, text, name):
        self.name = name
        self.lines = text.replace("\r\n", "\n").split("\n")
        for n, ln in enumerate(self.lines, 1):
            if "\t" in ln:
                raise Unsupported("%s line %d: tab" % (name, n))
            for ch, what in self.ODD.items():
                if ch in ln:
                    raise Unsupported("%s line %d: %s" % (name, n, what))

    def fail(self, n, why):
        raise Unsupported("%s line %d: %s" % (self.name, n + 1, why))

    @staticmethod
    def indent_of(ln):
        return len(ln) - len(ln.lstrip(" "))

    def skip(self, i):
        while i < len(self.lines):
            t = self.lines[i].strip()
            if t and not t.startswith("#"):
                break
            i += 1
        return i

    @staticmethod
    def strip_comment(v):
        """Cut a ' #' comment that is outside quotes."""
        quote = None
        for k, ch in enumerate(v):
            if quote:
                if ch == quote:
                    quote = None
            elif ch in "\"'":
                quote = ch
            elif ch == "#" and (k == 0 or v[k - 1] == " "):
                return v[:k].rstrip()
        return v.rstrip()

    @staticmethod
    def split_key(content):
        """(key, rest) when content is 'key: rest' or 'key:'; else None."""
        quote = None
        for k, ch in enumerate(content):
            if quote:
                if ch == quote:
                    quote = None
            elif ch in "\"'":
                quote = ch
            elif ch == ":" and (k + 1 == len(content) or content[k + 1] == " "):
                key = content[:k].strip()
                if len(key) >= 2 and key[0] == key[-1] and key[0] in "\"'":
                    key = key[1:-1]
                return key, content[k + 1:].strip()
        return None

    def scalar(self, v, n):
        v = self.strip_comment(v)
        if not v:
            return ""
        if v[0] in "&*!":
            self.fail(n, "anchor, alias or tag")
        if v == "{}":
            return {}
        if v[0] == "{":
            self.fail(n, "flow mapping")
        if v[0] == "[":
            if not v.endswith("]"):
                self.fail(n, "flow list over several lines")
            inner = v[1:-1].strip()
            if "[" in inner or "{" in inner:
                self.fail(n, "nested flow collection")
            if not inner:
                return []
            return [self.scalar(x.strip(), n) for x in inner.split(",")]
        if v[0] in "\"'":
            if len(v) < 2 or v[-1] != v[0]:
                self.fail(n, "bad quoted string")
            return v[1:-1]
        return v

    def block_scalar(self, i, parent_indent, style):
        """Lines after a '|' or '>' header: deeper than parent_indent, or blank."""
        j = i
        body = []
        while j < len(self.lines):
            ln = self.lines[j]
            if ln.strip() == "" or self.indent_of(ln) > parent_indent:
                body.append(ln)
                j += 1
            else:
                break
        while body and body[-1].strip() == "":
            body.pop()
        inds = [self.indent_of(b) for b in body if b.strip()]
        cut = min(inds) if inds else 0
        text = "\n".join(b[cut:] for b in body)
        if style.startswith(">"):
            text = " ".join(x.strip() for x in text.split("\n"))
        return text, j

    def parse_block(self, i, min_indent):
        i = self.skip(i)
        if i >= len(self.lines):
            return None, i
        ln = self.lines[i]
        ind = self.indent_of(ln)
        if ind < min_indent:
            return None, i
        content = ln.strip()
        if content == "-" or content.startswith("- "):
            return self.parse_list(i, ind)
        return self.parse_map(i, ind)

    def parse_list(self, i, ind):
        items = []
        while True:
            i = self.skip(i)
            if i >= len(self.lines):
                break
            ln = self.lines[i]
            if self.indent_of(ln) != ind or not (ln.strip() == "-" or ln.strip().startswith("- ")):
                break
            rest = ln.strip()[1:].strip()
            if rest == "":
                val, i = self.parse_block(i + 1, ind + 1)
                items.append(val)
            elif self.split_key(self.strip_comment(rest)) and not rest.startswith(('"', "'", "[", "{")):
                # a mapping inside the list item: its keys sit in the column after "- "
                col = len(ln.rstrip()) - len(rest)
                self.lines[i] = " " * col + rest
                val, i = self.parse_map(i, col)
                items.append(val)
            else:
                items.append(self.scalar(rest, i))
                i += 1
        return items, i

    def parse_map(self, i, ind):
        out = {}
        while True:
            i = self.skip(i)
            if i >= len(self.lines):
                break
            ln = self.lines[i]
            cur = self.indent_of(ln)
            if cur != ind:
                if cur > ind:
                    self.fail(i, "unexpected indentation")
                break
            content = ln.strip()
            if content == "-" or content.startswith("- "):
                break
            kv = self.split_key(content)
            if kv is None:
                self.fail(i, "not a 'key: value' line")
            key, rest = kv
            if key and key[0] in "&*!{[":
                self.fail(i, "anchor, alias, tag or flow key")
            if "\\" in key:
                self.fail(i, "a key with a backslash escape")
            if key != key.lower() and key.lower() in STRUCT_KEYS:
                self.fail(i, "a structure key that is not lower case: " + key)
            if key in out:
                self.fail(i, "duplicate key " + key)
            rest_nc = self.strip_comment(rest)
            if rest_nc == "":
                nxt = self.skip(i + 1)
                if nxt < len(self.lines):
                    nl = self.lines[nxt]
                    nind = self.indent_of(nl)
                    is_item = nl.strip() == "-" or nl.strip().startswith("- ")
                    if nind > ind or (nind == ind and is_item):
                        out[key], i = self.parse_block(nxt, ind if is_item else ind + 1)
                        continue
                out[key] = None
                i += 1
            elif rest_nc[0] in "|>":
                out[key], i = self.block_scalar(i + 1, ind, rest_nc)
            else:
                out[key] = self.scalar(rest, i)
                i += 1
        return out, i


def load(path):
    try:
        # newline="": keep a lone CR, so that the parser sees and refuses it
        with open(path, encoding="utf-8", newline="") as f:
            text = f.read()
    except UnicodeDecodeError as e:
        raise Unsupported("%s: not UTF-8: %s" % (os.path.basename(path), e))
    p = Parser(text, os.path.basename(path))
    doc, _ = p.parse_block(0, 0)
    if not isinstance(doc, dict):
        raise Unsupported("%s: not a mapping" % os.path.basename(path))
    return doc


WRITE_JOBS = ("draft", "tag", "publish")
PUSH_JOB = "image-push"
RELEASE_IF = "needs.plan.outputs.release == 'true'"


def as_list(v):
    if v is None:
        return []
    if isinstance(v, list):
        return [str(x) for x in v]
    return [str(v)]


def strip_expr(v):
    v = str(v).strip()
    if v.startswith("${{") and v.endswith("}}"):
        v = v[3:-2].strip()
    return v


# The permission values that do not write. Every other value counts as a write (an allow
# list: the parser does not decode escapes, so a value such as "wr\x69te" is not "write").
READ_VALUES = ("read", "none")


def write_perms(job):
    """The permissions of a job that are not on the read allow list (R2)."""
    perms = job.get("permissions")
    if perms is None:
        return {}
    if isinstance(perms, dict):
        return {k: v for k, v in perms.items() if str(v) not in READ_VALUES}
    if isinstance(perms, str) and perms == "read-all":
        return {}
    return {"*": perms}


def perm_problem(perms):
    """R11: None when perms (a parsed permissions value) cannot write; else the reason."""
    if isinstance(perms, dict):
        bad = sorted("%s: %s" % (k, v) for k, v in perms.items() if not isinstance(v, str) or v not in READ_VALUES)
        return ", ".join(bad) if bad else None
    if isinstance(perms, str) and perms == "read-all":
        return None
    return "%r" % (perms,)


FIRST_PARTY = re.compile(r"^actions/[A-Za-z0-9._-]+@[^\s/]+$")


def scan_other(folder, skip, errs):
    """R11: the parsed permissions of every other workflow file of folder cannot write."""
    for fname in sorted(os.listdir(folder)):
        if not fname.endswith((".yml", ".yaml")) or fname in skip:
            continue
        try:
            doc = load(os.path.join(folder, fname))
        except (Unsupported, OSError) as e:
            errs.append("WORKFLOW FAILED: R11 %s: cannot read the file, so a write permission cannot be excluded: %s" % (fname, e))
            continue
        places = [("top level", v) for k, v in doc.items() if k.lower() == "permissions"]
        jobs = [v for k, v in doc.items() if k.lower() == "jobs"]
        for js in jobs:
            if js is None:
                continue
            if not isinstance(js, dict):
                errs.append("WORKFLOW FAILED: R11 %s: jobs is not a mapping" % fname)
                continue
            for name, job in js.items():
                if not isinstance(job, dict):
                    errs.append("WORKFLOW FAILED: R11 %s: job %s is not a mapping" % (fname, name))
                    continue
                places += [("job " + name, v) for k, v in job.items() if k.lower() == "permissions"]
        for where, perms in places:
            why = perm_problem(perms)
            if why:
                errs.append("WORKFLOW FAILED: R11 %s: %s has a write permission (only release.yml may write): %s" % (fname, where, why))


def check_file(doc, fname, is_main, errs):
    """Rules that apply to every file: R1, R2 (no write in an interface file), R7."""
    if doc.get("permissions") != {"contents": "read"}:
        errs.append("WORKFLOW FAILED: R1 %s: top-level permissions must be exactly contents: read" % fname)
    jobs = doc.get("jobs") or {}
    for name, job in jobs.items():
        wp = write_perms(job)
        if not is_main and wp:
            errs.append("WORKFLOW FAILED: R2 %s: job of %s has a write permission: %s" % (name, fname, ",".join(sorted(wp))))
        for k, step in enumerate(job.get("steps") or []):
            run = step.get("run") if isinstance(step, dict) else None
            if run and "${{" in str(run):
                errs.append("WORKFLOW FAILED: R7 %s: step %d of %s has ${{ in its run block (use env:)" % (name, k + 1, fname))
    return jobs


def check(path):
    """Return (exit code, list of output lines) for the workflow file at path."""
    errs = []
    try:
        doc = load(path)
        root = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(path))))
        jobs = check_file(doc, os.path.basename(path), True, errs)
        names = list(jobs)
        write_names = [n for n in names if n in WRITE_JOBS or n == PUSH_JOB]
        non_write = [n for n in names if n not in write_names]
        # R2 in the main file
        for n in names:
            wp = write_perms(jobs[n])
            if not wp:
                continue
            if n in WRITE_JOBS:
                if set(wp) != {"contents"}:
                    errs.append("WORKFLOW FAILED: R2 %s: a write job may have contents: write only" % n)
            elif n == PUSH_JOB:
                if set(wp) != {"packages"}:
                    errs.append("WORKFLOW FAILED: R2 %s: the push job may have packages: write only, got %s" % (n, ",".join(sorted(wp))))
            elif n == "attest":
                if set(wp) != {"id-token", "attestations"}:
                    errs.append("WORKFLOW FAILED: R2 attest: write permissions must be exactly id-token and attestations, got %s" % ",".join(sorted(wp)))
            else:
                errs.append("WORKFLOW FAILED: R2 %s: only draft, tag, publish, %s (and attest, for id-token) may write: %s" % (n, PUSH_JOB, ",".join(sorted(wp))))
        # R3
        for n in write_names:
            cond = strip_expr(jobs[n].get("if", ""))
            if cond != RELEASE_IF:
                errs.append("WORKFLOW FAILED: R3 %s: if must be exactly %s, got '%s'" % (n, RELEASE_IF, cond))
        # R4
        for n in write_names:
            need = set(as_list(jobs[n].get("needs")))
            want = set(non_write)
            if n in ("tag", "publish") and "draft" in jobs:
                want.add("draft")
            if n == "publish" and "tag" in jobs:
                want.add("tag")
            if n == PUSH_JOB:
                want.update(w for w in WRITE_JOBS if w in jobs)
            missing = sorted(want - need)
            if missing:
                errs.append("WORKFLOW FAILED: R4 %s: needs must include %s" % (n, ", ".join(missing)))
        # R5
        if "attest" in jobs and "needs.plan.outputs.full == 'true'" not in strip_expr(jobs["attest"].get("if", "")):
            errs.append("WORKFLOW FAILED: R5 attest: if must name needs.plan.outputs.full == 'true'")
        # R6
        on = doc.get("on") or {}
        inputs = ((on.get("workflow_dispatch") or {}).get("inputs") or {}) if isinstance(on, dict) else {}
        mode = inputs.get("mode") or {}
        if (mode.get("type") != "choice" or sorted(as_list(mode.get("options"))) != ["dry-run", "release"]
                or mode.get("default") != "dry-run"):
            errs.append("WORKFLOW FAILED: R6 mode: must be a choice of exactly dry-run and release, default dry-run")
        if str((inputs.get("version") or {}).get("required", "false")) == "true":
            errs.append("WORKFLOW FAILED: R6 version: the input must not be required")
        # R12
        for n in write_names:
            if jobs[n].get("uses"):
                errs.append("WORKFLOW FAILED: R12 %s: a write job must not call a workflow (%s)" % (n, jobs[n].get("uses")))
            for k, step in enumerate(jobs[n].get("steps") or []):
                uses = step.get("uses") if isinstance(step, dict) else None
                if uses and not FIRST_PARTY.match(str(uses)):
                    errs.append("WORKFLOW FAILED: R12 %s: step %d uses %s; a write job may use only actions/<name>@<ref>" % (n, k + 1, uses))
        # R8 and the called files
        called = set()
        for n in names:
            uses = str(jobs[n].get("uses", ""))
            if not uses.startswith("./.github/workflows/"):
                continue
            target = os.path.join(root, uses[2:])
            if not os.path.isfile(target):
                errs.append("WORKFLOW FAILED: R8 %s: %s does not exist" % (n, uses))
                continue
            sub = load(target)
            subon = sub.get("on") or {}
            if not (isinstance(subon, dict) and "workflow_call" in subon):
                errs.append("WORKFLOW FAILED: R8 %s: %s has no workflow_call" % (n, uses))
            if os.path.basename(target).startswith("release-"):
                check_file(sub, os.path.basename(target), False, errs)
                called.add(os.path.basename(target))
        # R11
        scan_other(os.path.dirname(os.path.abspath(path)), called | {os.path.basename(path)}, errs)
        # R9
        group = str((doc.get("concurrency") or {}).get("group", ""))
        if "github.event_name" not in group:
            errs.append("WORKFLOW FAILED: R9 concurrency: the group must contain github.event_name, got '%s'" % group)
        # R10
        paths = as_list(((on.get("pull_request") or {}).get("paths")) if isinstance(on, dict) else None)
        for want in ("scripts/release/**", ".github/workflows/release*.yml"):
            if want not in paths:
                errs.append("WORKFLOW FAILED: R10 pull_request: paths must contain %s" % want)
    except Unsupported as e:
        return 2, ["WORKFLOW UNSUPPORTED: %s" % e]
    except OSError as e:
        return 2, ["WORKFLOW UNSUPPORTED: %s" % e]
    if errs:
        return 1, errs
    return 0, ["WORKFLOW ok jobs=%d write=%s" % (len(names), ",".join(sorted(write_names)))]


def self_test():
    good = os.path.join(HERE, "testdata", "workflows", "good")
    fails = 0
    count = 0

    def case(desc, want_rc, edits, want_text=None):
        nonlocal fails, count
        count += 1
        tmp = tempfile.mkdtemp(prefix="slicefs-wf.")
        try:
            root = os.path.join(tmp, "repo")
            shutil.copytree(good, root)
            wf = os.path.join(root, ".github", "workflows")
            for name, old, new in edits:
                p = os.path.join(wf, name)
                if old is None:
                    with open(p, "w", encoding="utf-8") as f:
                        f.write(new)
                    continue
                with open(p, encoding="utf-8") as f:
                    s = f.read()
                if old not in s:
                    print("  FAIL: %s (fixture has no %r)" % (desc, old))
                    fails += 1
                    return
                with open(p, "w", encoding="utf-8") as f:
                    f.write(s.replace(old, new, 1))
            rc, lines = check(os.path.join(wf, "release.yml"))
            text = "\n".join(lines)
            if rc != want_rc or (want_text and want_text not in text):
                print("  FAIL: %s (exit %s, want %s; want text %r)" % (desc, rc, want_rc, want_text))
                for ln in lines[:6]:
                    print("      | " + ln)
                fails += 1
            else:
                print("  ok: " + desc)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    print("check-workflow.py self-test")
    case("the good fixture passes", 0, [], "WORKFLOW ok jobs=11 write=draft,image-push,publish,tag")
    case("R1 top-level write permission", 1, [("release.yml", "permissions:\n  contents: read\n\nconcurrency", "permissions:\n  contents: write\n\nconcurrency")], "R1")
    case("R2 a non-write job with contents: write", 1, [("release.yml", "  audit:\n    needs: [plan, check]\n    runs-on: ubuntu-latest\n", "  audit:\n    needs: [plan, check]\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n")], "R2 audit")
    case("R2 attest with another write permission", 1, [("release.yml", "      attestations: write\n", "      attestations: write\n      packages: write\n")], "R2 attest")
    case("R2 a job of a release-*.yml with a write permission", 1, [("release-linux.yml", "  not-built:\n    runs-on: ubuntu-latest\n", "  not-built:\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n")], "R2 not-built")
    case("R2 a job of release-dist.yml with packages: write", 1, [("release-dist.yml", "  channel-test:\n    runs-on: ubuntu-latest\n", "  channel-test:\n    runs-on: ubuntu-latest\n    permissions:\n      contents: read\n      packages: write\n")], "R2 channel-test")
    case("R4 draft does not need dist", 1, [("release.yml", "    needs: [plan, check, audit, bench, linux, dist, attest]\n", "    needs: [plan, check, audit, bench, linux, attest]\n")], "R4 draft")
    case("R3 a write job with a status function", 1, [("release.yml", "    if: ${{ needs.plan.outputs.release == 'true' }}", "    if: always() && needs.plan.outputs.release == 'true'")], "R3 tag")
    case("R3 a write job with no if", 1, [("release.yml", "    if: needs.plan.outputs.release == 'true'\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n    steps:\n      - run: echo draft", "    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n    steps:\n      - run: echo draft")], "R3 draft")
    case("R4 tag does not need audit", 1, [("release.yml", "    needs: [plan, check, audit, bench, linux, dist, attest, draft]\n", "    needs: [plan, check, bench, linux, dist, attest, draft]\n")], "R4 tag")
    case("R4 publish does not need tag", 1, [("release.yml", "      - draft\n      - tag\n", "      - draft\n")], "R4 publish")
    push_needs = "    needs: [plan, check, audit, bench, linux, dist, attest, draft, tag, publish]\n"
    case("R2 the push job with contents: write", 1, [("release.yml", "      contents: read\n      packages: write\n", "      contents: write\n      packages: write\n")], "R2 image-push")
    case("R2 packages: write in bench", 1, [("release.yml", "  bench:\n    needs: [plan, check, linux]\n    if: needs.plan.outputs.full == 'true'\n    runs-on: ubuntu-latest\n", "  bench:\n    needs: [plan, check, linux]\n    if: needs.plan.outputs.full == 'true'\n    runs-on: ubuntu-latest\n    permissions:\n      contents: read\n      packages: write\n")], "R2 bench")
    case("R3 the push job without the exact if", 1, [("release.yml", push_needs + "    if: needs.plan.outputs.release == 'true'\n", push_needs + "    if: success() && needs.plan.outputs.release == 'true'\n")], "R3 image-push")
    case("R4 the push job does not need publish", 1, [("release.yml", push_needs, push_needs.replace(", publish]", "]"))], "R4 image-push")
    ci_read = "permissions:\n  contents: read\n\njobs:\n  test:"
    job_perm = "    runs-on: ubuntu-latest\n"
    top_w = "R11 ci.yml: top level has a write permission"
    job_w = "R11 ci.yml: job test has a write permission"
    unread = "R11 ci.yml: cannot read the file"
    case("R11 ci.yml with contents: write", 1, [("ci.yml", ci_read, ci_read.replace("contents: read", "contents: write"))], top_w)
    case("R11 ci.yml with permissions: write-all", 1, [("ci.yml", "permissions:\n  contents: read\n", "permissions: write-all\n")], top_w)
    case("R11 a job of ci.yml with permissions: write-all", 1, [("ci.yml", job_perm, job_perm + "    permissions: write-all\n")], job_w)
    case("R11 ci.yaml with contents: write", 1, [("ci.yaml", None, "on: push\npermissions:\n  contents: write\njobs:\n  t:\n    runs-on: ubuntu-latest\n")], "R11 ci.yaml: top level has a write permission")
    case("R11 ci.yml with contents: \"write\"", 1, [("ci.yml", ci_read, ci_read.replace("contents: read", "contents: \"write\""))], top_w)
    case("R11 ci.yml with contents: 'write'", 1, [("ci.yml", ci_read, ci_read.replace("contents: read", "contents: 'write'"))], top_w)
    case("R11 ci.yml with an escaped contents: \"wr\\x69te\"", 1, [("ci.yml", ci_read, ci_read.replace("contents: read", "contents: \"wr\\x69te\""))], top_w)
    case("R11 a job of ci.yml with packages: 'write'", 1, [("ci.yml", job_perm, job_perm + "    permissions:\n      packages: 'write'\n")], job_w)
    case("R11 ci.yml with write on the line after contents:", 1, [("ci.yml", ci_read, ci_read.replace("contents: read", "contents:\n    write"))], unread)
    case("R11 a job of ci.yml with write on the line after contents:", 1, [("ci.yml", job_perm, job_perm + "    permissions:\n      contents:\n        write\n")], unread)
    case("R11 ci.yml with a flow mapping {contents: write}", 1, [("ci.yml", ci_read, ci_read.replace("permissions:\n  contents: read", "permissions: {contents: write}"))], unread)
    case("R11 a job of ci.yml with a flow mapping { contents: write }", 1, [("ci.yml", job_perm, job_perm + "    permissions: { contents: write }\n")], unread)
    case("R11 ci.yml with an escaped key \"p\\x65rmissions\"", 1, [("ci.yml", "permissions:\n  contents: read\n", "\"p\\x65rmissions\": write-all\n")], unread)
    case("R11 ci.yml that starts with a byte order mark", 1, [("ci.yml", "name: CI\n", "\ufeffpermissions: write-all\nname: CI\n")], "ci.yml line 1: byte order mark")
    for ch, what in (("\u2028", "line separator"), ("\u2029", "paragraph separator"), ("\x85", "next line"), ("\r", "carriage return")):
        case("R11 ci.yml with permissions: write-all after a U+%04X line break" % ord(ch), 1, [("ci.yml", "name: CI\n", "name: CI" + ch + "permissions: write-all\n")], what)
    case("R11 ci.yml with Permissions: write-all", 1, [("ci.yml", "permissions:\n  contents: read\n", "Permissions: write-all\n")], unread)
    case("R11 ci.yml with Jobs:", 1, [("ci.yml", "jobs:\n  test:", "Jobs:\n  test:")], unread)
    case("a Uses: key in release.yml is refused", 2, [("release.yml", "    steps:\n      - uses: actions/checkout@v4", "    steps:\n      - Uses: actions/checkout@v4")], "not lower case")
    case("R11 a read-only file with write in text passes", 0, [("other.yml", None,
         "name: Other\n"
         "# contents: write (a comment)\n"
         "on: push\n"
         "permissions:\n"
         "  contents: read\n"
         "  actions: none\n"
         "jobs:\n"
         "  a:\n"
         "    name: \"contents: write\"\n"
         "    runs-on: ubuntu-latest\n"
         "    permissions: read-all\n"
         "    steps:\n"
         "      - run: |\n"
         "          echo 'contents: write'\n"
         "          echo 'permissions: write-all'\n"
         "  b:\n"
         "    runs-on: ubuntu-latest\n"
         "    permissions: {}\n"
         "    steps:\n"
         "      - name: \"packages: 'write'\"\n"
         "        run: echo ok  # pull-requests: write\n")], "WORKFLOW ok")
    case("R2 a non-write job with an escaped contents: \"wr\\x69te\"", 1, [("release.yml", "  audit:\n    needs: [plan, check]\n    runs-on: ubuntu-latest\n", "  audit:\n    needs: [plan, check]\n    runs-on: ubuntu-latest\n    permissions:\n      contents: \"wr\\x69te\"\n")], "R2 audit")
    case("R12 a write job that uses docker/login-action@v3", 1, [("release.yml", "          name: image-amd64\n          path: images\n", "          name: image-amd64\n          path: images\n      - uses: docker/login-action@v3\n")], "R12 image-push")
    case("R2 contents: write in a job of release-dist.yml", 1, [("release-dist.yml", "  channel-test:\n    runs-on: ubuntu-latest\n", "  channel-test:\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n")], "R2 channel-test")
    case("R5 attest runs always", 1, [("release.yml", "    needs: [plan, linux, dist]\n    if: needs.plan.outputs.full == 'true'\n", "    needs: [plan, linux, dist]\n")], "R5 attest")
    case("R6 mode default release", 1, [("release.yml", "        default: dry-run\n", "        default: release\n")], "R6")
    case("R6 a third mode option", 1, [("release.yml", "          - release\n", "          - release\n          - both\n")], "R6")
    case("R6 version required", 1, [("release.yml", "        required: false\n", "        required: true\n")], "R6")
    case("R7 an input in a run block", 1, [("release.yml", "          echo \"one\"\n", "          echo \"${{ inputs.version }}\"\n")], "R7 check")
    case("R8 uses of a missing file", 1, [("release.yml", "release-linux.yml", "release-missing.yml")], "R8 linux")
    case("R8 a called file with no workflow_call", 1, [("release-linux.yml", "workflow_call:", "workflow_dispatch:")], "R8 linux")
    case("R9 a group with no event name", 1, [("release.yml", "group: release-${{ github.event_name }}-${{ github.ref }}", "group: release-${{ github.ref }}")], "R9")
    case("R10 no scripts/release/** path", 1, [("release.yml", "      - \"scripts/release/**\"\n", "")], "R10")
    case("a tab is refused", 2, [("release.yml", "    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4", "\truns-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4")], "tab")
    case("a flow mapping is refused", 2, [("release.yml", "    permissions:\n      contents: write\n    steps:\n      - run: echo tag", "    permissions: { contents: write }\n    steps:\n      - run: echo tag")], "flow mapping")
    case("an anchor is refused", 2, [("release.yml", "  plan:\n", "  plan: &p\n")], "anchor")
    if fails:
        print("SELFTEST FAILED: check-workflow.py %d of %d cases" % (fails, count))
        return 1
    print("SELFTEST check-workflow.py ok cases=%d" % count)
    return 0


def main(argv):
    if len(argv) >= 2 and argv[1] == "--self-test":
        return self_test()
    path = argv[1] if len(argv) >= 2 else os.path.join(HERE, "..", "..", ".github", "workflows", "release.yml")
    rc, lines = check(path)
    for ln in lines:
        print(ln)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
