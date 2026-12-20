"""Opt-in native release measurements against disposable loopback Jellyfin."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import time
from counters import measure
from test_jellyfin import local_server, seed_scroll_fixture, TARGET, HOST


def executable():
    build = subprocess.run(["cargo", "test", "--release", "--locked", "-p", "audio-spike",
                            "--lib", "--no-run", "--message-format=json-render-diagnostics"],
                           stdout=subprocess.PIPE, check=True, encoding="utf-8")
    exe, = (item["executable"] for item in map(json.loads, build.stdout.splitlines())
            if item.get("executable") and item["target"]["name"] == "audio_spike")
    return exe


def run(exe, server, client, output, mode):
    env = {k:v for k,v in os.environ.items() if not k.upper().startswith(("JF_", "LOCAL_TEST_"))}
    env.update(LOCAL_TEST_PORT=str(server.https), LOCAL_TEST_CA=str(server.tmp / "root.pem"),
               LOCAL_TEST_PASSWORD=server.password, LOCAL_TEST_DIR=str(client),
               BENCH_MODE=mode, SLINT_SCALE_FACTOR="1", NO_PROXY=HOST,
               SLINT_DEBUG_PERFORMANCE="refresh_lazy,console")
    filename = client / "phase"
    if filename.exists():
        filename.write_text("launch", encoding="utf-8")
    def phase():
        try:
            return filename.read_text(encoding="utf-8") or "transition"
        except OSError:
            return "launch"
    def running():
        if test.poll() is not None:
            return False
        if (client / "seed-request").exists() and not (client / "seed-ready").exists():
            seed_scroll_fixture(client)
            (client / "seed-ready").touch()
        return True

    trace = output.with_suffix(".log")
    print(output.name, flush=True)
    start = time.monotonic()
    with trace.open("xb") as log, subprocess.Popen(
            [exe, "gui::tests::bench::performance", "--exact", "--ignored", "--nocapture"],
            stdout=log, stderr=subprocess.STDOUT, env=env) as test:
        try:
            measure([test.pid], output.with_suffix(".jsonl"), 2700 if mode=="full" else 190,
                    running, phase, startup=mode=="full")
            code = test.wait(timeout=10)
        finally:
            if test.poll() is None:
                test.terminate()
                test.wait(timeout=10)
    print("Elapsed seconds including sampling boundary", round(time.monotonic()-start, 3))
    lines = trace.read_text(encoding="utf-8", errors="replace").splitlines()
    if any(server.password in line or server.token in line for line in lines):
        raise RuntimeError("sensitive content in local diagnostic")
    for line in lines:
        if line.startswith("BENCH "):
            print(line)
    if code or not any("BENCH exit_ms=" in line for line in lines):
        raise RuntimeError("benchmark incomplete, inspect local diagnostics")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--temporary-server", action="store_true", required=True)
    parser.add_argument("--mode", choices=["smoke", "full"], required=True)
    parser.add_argument("--runs", type=int, choices=range(1, 11), default=3)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    exe = executable()
    with local_server() as server:
        server.library(benchmark=True)
        for iteration in range(1, args.runs+1):
            client = server.tmp / f"client-{iteration}"
            for stage in ("cold","warm"):
                run(exe, server, client, args.output/f"{iteration}-{stage}", args.mode)
            if any((client / "data").iterdir()) or any((client / "cache").iterdir()):
                raise RuntimeError("account not cleared")
