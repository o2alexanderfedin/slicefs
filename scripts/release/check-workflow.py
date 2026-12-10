#!/usr/bin/env python3
# self-test: offline
"""Structure rules of .github/workflows/release.yml and the release-*.yml files it calls.

  python3 -I scripts/release/check-workflow.py [FILE]   check FILE (default .github/workflows/release.yml)
  python3 -I scripts/release/check-workflow.py --self-test

Rules (the owner rule: only one job can write, and only a release from main reaches it):
  R1  top-level permissions is exactly contents: read, in each file
  R2  only jobs draft, tag, publish may have contents: write; only a job attest may have
      another write permission (exactly id-token and attestations); no job of a release-*.yml has one
  R3  the if of each write job is exactly needs.plan.outputs.release == 'true' (no status function)
  R4  draft needs every non-write job; tag needs those and draft; publish needs those, draft and tag
  R5  a job attest has an if that names needs.plan.outputs.full == 'true'
  R6  input mode is a choice of exactly dry-run and release, default dry-run; input version is not required
  R7  no ${{ inside a run: block (inputs reach the shell through env:)
  R8  every uses: ./.github/workflows/X names a file that exists and has workflow_call
  R9  the concurrency group contains github.event_name
  R10 the pull_request paths contain scripts/release/** and .github/workflows/release*.yml

It reads the constrained YAML of these files (block mappings and lists, flow lists of plain
words, block scalars). It refuses tabs, anchors, aliases, tags and flow mappings with exit 2.
Python 3 standard library only.

Output: "WORKFLOW ok jobs=<n> write=<names>", or one "WORKFLOW FAILED: <rule> <job>: <why>"
line per break (exit 1). Exit 2: the file is outside the supported YAML.
"""
import os
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))


def check(path):
    """Return (exit code, list of output lines) for the workflow file at path."""
    return 1, ["WORKFLOW FAILED: not done"]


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
                with open(p) as f:
                    s = f.read()
                if old not in s:
                    print("  FAIL: %s (fixture has no %r)" % (desc, old))
                    fails += 1
                    return
                with open(p, "w") as f:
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
    case("the good fixture passes", 0, [], "WORKFLOW ok jobs=8 write=draft,publish,tag")
    case("R1 top-level write permission", 1, [("release.yml", "permissions:\n  contents: read\n\nconcurrency", "permissions:\n  contents: write\n\nconcurrency")], "R1")
    case("R2 a non-write job with contents: write", 1, [("release.yml", "  audit:\n    needs: [plan, check]\n    runs-on: ubuntu-latest\n", "  audit:\n    needs: [plan, check]\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n")], "R2 audit")
    case("R2 attest with another write permission", 1, [("release.yml", "      attestations: write\n", "      attestations: write\n      packages: write\n")], "R2 attest")
    case("R2 a job of a release-*.yml with a write permission", 1, [("release-linux.yml", "  not-built:\n    runs-on: ubuntu-latest\n", "  not-built:\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n")], "R2 not-built")
    case("R3 a write job with a status function", 1, [("release.yml", "    if: ${{ needs.plan.outputs.release == 'true' }}", "    if: always() && needs.plan.outputs.release == 'true'")], "R3 tag")
    case("R3 a write job with no if", 1, [("release.yml", "    if: needs.plan.outputs.release == 'true'\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n    steps:\n      - run: echo draft", "    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n    steps:\n      - run: echo draft")], "R3 draft")
    case("R4 tag does not need audit", 1, [("release.yml", "    needs: [plan, check, audit, linux, attest, draft]\n", "    needs: [plan, check, linux, attest, draft]\n")], "R4 tag")
    case("R4 publish does not need tag", 1, [("release.yml", "      - draft\n      - tag\n", "      - draft\n")], "R4 publish")
    case("R5 attest runs always", 1, [("release.yml", "    if: needs.plan.outputs.full == 'true'\n", "")], "R5 attest")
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
