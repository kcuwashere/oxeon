#!/usr/bin/env python3
"""Runs `cargo test`'s test binaries side by side instead of one after another.

    scripts/test.py [cargo test options] [-- test binary options]
    scripts/test.py --workspace --locked
    scripts/test.py -p oxeon-compiler -- --test-threads=4
    scripts/test.py --part 1/2 --workspace --locked
    scripts/test.py --changed --workspace

Builds as `cargo test --no-run` does with the same options, then runs every
test binary as `cargo test` would (in its package's directory, with Cargo's
variables), several at once, the slowest first, and the doc tests. Each
binary still runs its own tests in threads, in one process, as before: only
the binaries overlap. Every binary runs even after one fails (`cargo test`
stops at the first). Prints a line per binary, a failed one's output, and
the slowest few.

OXEON_TEST_JOBS sets how many binaries run at once (default: half the CPUs it
may use, at least 4). How long each took last time is kept in the target
directory (`test-times.json`), to start the slow ones first.

`--part I/N` runs only the I-th of N parts, for CI's jobs to share the
binaries: every binary is in exactly one part, split by the times in
`scripts/test-weights.json` (the same on every machine; a binary not listed
counts as 5 s). The weights are the Windows job's times (the slowest
system, so its parts finish together). Refresh the file from a CI log's `ok`
lines when the split gets uneven.

`--changed` still builds everything the options say (so Cargo's features
stay the workspace's), but runs only the binaries of the packages the branch
changed (against where it left origin/main, or OXEON_CHANGED_BASE;
uncommitted files included) and
of the workspace packages that depend on them. A changed file outside a
package (`Cargo.lock`, `docs/`, `scripts/`, ...) runs them all.
"""

import json
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

args = sys.argv[1:]
part = None
if "--part" in args[: args.index("--") if "--" in args else len(args)]:
    i = args.index("--part")
    part = tuple(int(n) for n in args[i + 1].split("/"))
    if not 1 <= part[0] <= part[1]:
        sys.exit(f"--part {args[i + 1]}: expected I/N with 1 <= I <= N")
    del args[i : i + 2]
changed = "--changed" in args[: args.index("--") if "--" in args else len(args)]
if changed:
    args.remove("--changed")
if "--" in args:
    i = args.index("--")
    cargo_args, bin_args = args[:i], args[i + 1 :]
else:
    cargo_args, bin_args = args, []
cargo = os.environ.get("CARGO", "cargo")

# Build, and list the test binaries.
build = subprocess.run(
    [cargo, "test", "--no-run", "--message-format=json-render-diagnostics", *cargo_args],
    stdout=subprocess.PIPE,
    text=True,
)
binaries = []
target_dir = None
for line in build.stdout.splitlines():
    msg = json.loads(line)
    if msg.get("reason") == "compiler-artifact" and msg["profile"]["test"] and msg.get("executable"):
        package = msg["package_id"]
        kind = msg["target"]["kind"][0]
        name = "unittests" if kind in ("lib", "proc-macro") else f"{kind} {msg['target']['name']}"
        binaries.append(
            {
                "exe": msg["executable"],
                "manifest": msg["manifest_path"],
                "label": f"{Path(msg['manifest_path']).parent.name} {name}",
            }
        )
    if msg.get("reason") == "build-finished" and not msg["success"]:
        sys.exit(101)
if build.returncode != 0:
    sys.exit(build.returncode)

# The target directory, for the timings.
meta = subprocess.run(
    [cargo, "metadata", "--format-version=1", "--no-deps"], stdout=subprocess.PIPE, text=True, check=True
)
target_dir = Path(json.loads(meta.stdout)["target_directory"])
times_file = target_dir / "test-times.json"
try:
    last = json.loads(times_file.read_text())
except (OSError, ValueError):
    last = {}


def package_env(manifest):
    """The variables `cargo test` sets for a test binary of the package at `manifest`."""
    env = dict(os.environ)
    env["CARGO"] = cargo
    env["CARGO_MANIFEST_DIR"] = str(Path(manifest).parent)
    env["CARGO_MANIFEST_PATH"] = manifest
    pkg = packages.get(manifest)
    if pkg:
        env["CARGO_PKG_NAME"] = pkg["name"]
        env["CARGO_PKG_VERSION"] = pkg["version"]
    return env


packages = {p["manifest_path"]: p for p in json.loads(meta.stdout)["packages"]}

try:
    cpus = len(os.sched_getaffinity(0))
except AttributeError:
    cpus = os.cpu_count() or 4
jobs = int(os.environ.get("OXEON_TEST_JOBS", "0")) or max(4, cpus // 2)


def affected():
    """The manifests of the packages `--changed` tests, or None for all."""
    git = lambda *a: subprocess.run(["git", *a], stdout=subprocess.PIPE, text=True).stdout.split("\n")
    root = Path(git("rev-parse", "--show-toplevel")[0])
    base = os.environ.get("OXEON_CHANGED_BASE") or git("merge-base", "HEAD", "origin/main")[0]
    if not base:
        return None
    files = {
        f
        for f in git("diff", "--name-only", base) + git("ls-files", "--others", "--exclude-standard")
        if f
    }
    dirs = {Path(m).parent: m for m in packages}
    hit = set()
    for f in files:
        path = root / f
        owner = max((d for d in dirs if d in path.parents), key=lambda d: len(d.parts), default=None)
        if owner is None:
            print(f"--changed: {f} isn't in a package: all of them", flush=True)
            return None
        hit.add(dirs[owner])
    # And every workspace package depending on one of them, any kind.
    by_name = {p["name"]: m for m, p in packages.items()}
    grew = True
    while grew:
        grew = False
        for m, p in packages.items():
            if m not in hit and any(by_name.get(d["name"]) in hit for d in p["dependencies"]):
                hit.add(m)
                grew = True
    print("--changed: " + (", ".join(sorted(packages[m]["name"] for m in hit)) or "nothing"), flush=True)
    return hit


if changed:
    keep = affected()
    if keep is not None:
        binaries = [b for b in binaries if b["manifest"] in keep]
queue = sorted(binaries, key=lambda b: -last.get(b["label"], 1e9))
# The doc tests: one `cargo test --doc` for all of them (fast, and it
# builds what it runs), started with the rest. As with `cargo test`, none
# when the options pick targets (`--lib`, `--test x`, `--all-targets`, ...).
picks = {"--lib", "--bins", "--bin", "--tests", "--test", "--examples", "--example", "--benches", "--bench", "--all-targets", "--doc"}
has_lib = any(b["label"].endswith(" unittests") for b in binaries) and not picks & {
    a.split("=")[0] for a in cargo_args
}
lock = threading.Lock()
results = []
started = time.monotonic()


def run(job):
    t0 = time.monotonic()
    if job == "doc":
        cmd = [cargo, "test", "--doc", *cargo_args, "--", *bin_args]
        proc = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
        label = "doc tests"
    else:
        proc = subprocess.run(
            [job["exe"], *bin_args],
            cwd=Path(job["manifest"]).parent,
            env=package_env(job["manifest"]),
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            errors="replace",
        )
        label = job["label"]
    took = time.monotonic() - t0
    with lock:
        results.append((label, proc.returncode, took, proc.stdout))
        if proc.returncode != 0:
            print(f"FAIL  {label} ({took:.0f}s)\n{proc.stdout}", flush=True)
        else:
            print(f"ok    {label} ({took:.0f}s)", flush=True)


def worker():
    while True:
        with lock:
            if not queue:
                return
            job = queue.pop(0)
        run(job)


if has_lib:
    queue.insert(min(len(queue), jobs), "doc")
if part:
    # Longest first, each to the part with the least so far: the same
    # split on every machine, from the committed weights only.
    weights = json.loads((Path(__file__).parent / "test-weights.json").read_text())
    label = lambda job: "doc tests" if job == "doc" else job["label"]
    loads = [0.0] * part[1]
    mine = set()
    for job in sorted(queue, key=lambda j: (-weights.get(label(j), 5), label(j))):
        k = loads.index(min(loads))
        loads[k] += weights.get(label(job), 5)
        if k == part[0] - 1:
            mine.add(label(job))
    queue = [j for j in queue if label(j) in mine]
threads = [threading.Thread(target=worker) for _ in range(jobs)]
for t in threads:
    t.start()
for t in threads:
    t.join()

times = dict(last)
for label, _, took, _ in results:
    times[label] = round(took, 1)
try:
    times_file.write_text(json.dumps(times, indent=0, sort_keys=True))
except OSError:
    pass

failed = [r for r in results if r[1] != 0]
passed = sum(
    int(line.split(" passed")[0].rsplit(" ", 1)[1])
    for r in results
    for line in r[3].splitlines()
    if line.startswith("test result:")
)
slowest = ", ".join(f"{label} {took:.0f}s" for label, _, took, _ in sorted(results, key=lambda r: -r[2])[:5])
print(
    (f"part {part[0]} of {part[1]}: " if part else "")
    + f"{len(results) - len(failed)} of {len(results)} test binaries passed ({passed} tests), "
    f"{jobs} at once, in {time.monotonic() - started:.0f}s; slowest: {slowest}"
)
sys.exit(1 if failed else 0)
