"""Runs GpuVM's test layers and records which commit passed them.

    python tests/layers.py                 # ui, host, app and agent: a few minutes, nothing installed, the PC stays usable
    python tests/layers.py --only ui       # one layer, recorded on its own for this commit
    python tests/layers.py --repeat 10     # each layer ten times in a row: the confidence check for a new layer

Layers:
    ui    the production UI in Edge against a fake service (Playwright, app/tests/ui)
    host  the service against an in-memory Hyper-V (cargo nextest --features fake-platform, app/host)
    app   the app crate: agents, MCP contract, viewer state (cargo nextest, app/src-tauri)
    agent the program that runs inside the machines (cargo nextest, guest/agent)
    real  the short run on real machines (tests/real), recorded by its own runner

A layer is recorded in tests/.layers-pass.json only when it passed with no failure and no flaky test, on a commit
with no uncommitted changes. The record also lists every test still marked as an app bug. scripts/release.py
refuses a commit that lacks any layer or still has such a mark.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP = ROOT / "app"
STAMP = ROOT / "tests" / ".layers-pass.json"
FAST = ("ui", "host", "app", "agent")
REQUIRED = (*FAST, "real")
# Every child runs below normal priority, so the person keeps a responsive PC while the layers build and run.
LOW = subprocess.BELOW_NORMAL_PRIORITY_CLASS if os.name == "nt" else 0


def git(*args: str) -> str:
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()


def run(cmd: list[str], cwd: Path, env: dict | None = None) -> tuple[int, list[str]]:
    """Runs a command with its output shown as it comes; returns its exit code and its lines."""
    print(f"\n$ {' '.join(cmd)}  (in {cwd.relative_to(ROOT).as_posix() or '.'})", flush=True)
    child = subprocess.Popen(cmd, cwd=cwd, env={**os.environ, **(env or {})}, creationflags=LOW, shell=os.name == "nt",
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
    lines = []
    for line in child.stdout:
        print(line, end="", flush=True)
        lines.append(line)
    return child.wait(), lines


def free_port() -> int:
    import socket
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def ui(repeat: int, jobs: int, run_id: str) -> dict:
    if not (APP / "node_modules" / "@playwright" / "test").exists():
        sys.exit("app/node_modules is missing: run `npm ci` in app first.")
    port = free_port()
    cmd = ["npx", "playwright", "test", f"--workers={jobs}"] + ([f"--repeat-each={repeat}"] if repeat > 1 else [])
    code, _ = run(cmd, APP, {"GPUVM_UI_PORT": str(port), "GPUVM_UI_RUN": run_id})
    report = APP / "test-results" / str(port) / run_id / "report.json"
    if not report.exists():
        return {"ok": False, "error": f"no report ({code})"}
    s = json.loads(report.read_text(encoding="utf-8"))["stats"]
    result = {"passed": s["expected"], "failed": s["unexpected"], "flaky": s["flaky"], "skipped": s["skipped"]}
    return {**result, "ok": code == 0 and not s["unexpected"] and not s["flaky"] and s["expected"] > 0, "report": report.relative_to(ROOT).as_posix()}


def nextest(crate: Path, repeat: int, jobs: int, features: list[str], env: dict | None = None, target: Path | None = None) -> dict:
    """The crate's tests, after its lints: clippy fails on what [lints] denies, an unsafe block without its reason above all."""
    code, _ = run(["cargo", "clippy", "--all-targets", "-j", str(jobs), *features], crate, env)
    if code != 0:
        return {"ok": False, "error": "clippy"}
    junit = (target or crate / "target") / "nextest" / "default" / "junit.xml"
    totals = {"passed": 0, "failed": 0, "flaky": 0, "skipped": 0}
    for _ in range(repeat):
        junit.unlink(missing_ok=True)
        code, lines = run(["cargo", "nextest", "run", "-j", str(jobs), "--build-jobs", str(jobs), *features], crate, env)
        if not junit.exists():
            return {**totals, "ok": False, "error": f"no JUnit report ({code})"}
        suites = ET.parse(junit).getroot()
        tests, failures, errors = (int(suites.get(k, 0)) for k in ("tests", "failures", "errors"))
        # The JUnit report leaves out the tests nextest didn't run (ignored ones); its summary line counts them.
        summary = next((l for l in reversed(lines) if "Summary" in l and "tests run" in l), "")
        skipped = int(m[1]) if (m := re.search(r"(\d+) skipped", summary)) else 0
        totals["passed"] += tests - failures - errors
        totals["failed"] += failures + errors
        totals["skipped"] += skipped
        if code != 0:
            break
    return {**totals, "ok": totals["failed"] == 0 and totals["passed"] > 0 and code == 0}


def host(repeat: int, jobs: int, _: str) -> dict:
    return nextest(APP / "host", repeat, jobs, ["--features", "fake-platform"])


def app(repeat: int, jobs: int, _: str) -> dict:
    # A checkout has neither the built UI nor the bundled programs (Sunshine, the viewer); the tests need neither.
    dist = APP / "src-tauri" / "target" / "test-dist"
    dist.mkdir(parents=True, exist_ok=True)
    (dist / "index.html").write_text("<!doctype html><title>GpuVM tests</title>", encoding="utf-8")
    config = {"bundle": {"resources": None}, "build": {"frontendDist": dist.as_posix()}}
    return nextest(APP / "src-tauri", repeat, jobs, [], {"TAURI_CONFIG": json.dumps(config)})


def agent(repeat: int, jobs: int, _: str) -> dict:
    # Its target folder is outside guest/, which the installer ships as is (guest/agent/.cargo/config.toml).
    return nextest(ROOT / "guest" / "agent", repeat, jobs, [], target=APP / "guest-agent-target")


LAYERS = {"ui": ui, "host": host, "app": app, "agent": agent}


def load_stamp(head: str) -> dict:
    try:
        record = json.loads(STAMP.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        record = {}
    return record if record.get("commit") == head else {"commit": head, "layers": {}}


APP_BUG_MARK = re.compile(r'#\[ignore\s*=\s*"app bug|test\.fail\(\s*true\s*,\s*["\'`]app bug')


def app_bug_marks() -> list[str]:
    """Tests still marked as a known app bug: they pass while the bug lives, so a release must not ignore them."""
    found = []
    for path in git("ls-files", "app").splitlines():
        if not path.endswith((".rs", ".ts", ".tsx")):
            continue
        text = (ROOT / path).read_text(encoding="utf-8", errors="replace")
        found += [f"{path}:{text.count(chr(10), 0, m.start()) + 1}" for m in APP_BUG_MARK.finditer(text)]
    return found


def commit_state() -> tuple[str, bool]:
    return git("rev-parse", "HEAD"), bool(git("status", "--porcelain"))


def record(head: str, name: str, result: dict) -> None:
    stamp = load_stamp(head)
    stamp["layers"][name] = {k: v for k, v in result.items() if k != "ok"}
    stamp["app_bug_marks"] = app_bug_marks()
    STAMP.write_text(json.dumps(stamp, indent=2) + "\n", encoding="utf-8")


def positive(value: str) -> int:
    n = int(value)
    if n < 1:
        raise argparse.ArgumentTypeError("must be 1 or more")
    return n


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--only", help="comma-separated layers: " + ",".join(FAST))
    ap.add_argument("--repeat", type=positive, default=1, help="run each layer this many times in a row")
    ap.add_argument("--jobs", type=positive, default=max(1, min(4, (os.cpu_count() or 2) // 2)), help="test workers and build jobs")
    a = ap.parse_args()
    names = [n.strip() for n in a.only.split(",")] if a.only else list(FAST)
    if unknown := [n for n in names if n not in LAYERS]:
        ap.error(f"unknown layer: {', '.join(unknown)} (use {', '.join(FAST)}; the real layer has its own runner)")

    head, dirty = commit_state()
    run_id = datetime.now(timezone.utc).strftime("layers-%Y%m%dT%H%M%SZ")
    results, unrecorded = {}, []
    for name in names:
        started = time.monotonic()
        result = LAYERS[name](a.repeat, a.jobs, run_id)
        result["seconds"] = round(time.monotonic() - started)
        result["runs"] = a.repeat
        result["at"] = datetime.now(timezone.utc).isoformat(timespec="seconds")
        results[name] = result
        # The tree may change while a layer runs (a checkout, an edit): the result only counts for the commit it started on.
        if result["ok"] and not dirty and commit_state() == (head, False):
            record(head, name, result)
        elif result["ok"]:
            unrecorded.append(name)

    print("\nlayer  passed  failed  flaky  skipped  time")
    for name, r in results.items():
        print(f"{name:<6} {r.get('passed', 0):>6}  {r.get('failed', 0):>6}  {r.get('flaky', 0):>5}  {r.get('skipped', 0):>7}  {r['seconds']} s"
              + ("" if r["ok"] else f"   FAILED {r.get('error', '')}"))
    if unrecorded:
        print(f"\nNot recorded ({', '.join(unrecorded)}): the tree had uncommitted changes or moved to another commit during the run.")
    stamp = load_stamp(head)
    missing = [n for n in REQUIRED if n not in stamp["layers"]]
    print(f"\nCommit {head[:8]}: " + ("every layer passed." if not missing else f"still needs {', '.join(missing)}."))
    if marks := app_bug_marks():
        print(f"Tests still marked as an app bug ({len(marks)}), which block a release:")
        print("\n".join(f"  {m}" for m in marks))
    return 0 if all(r["ok"] for r in results.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
