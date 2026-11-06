#!/usr/bin/env python3
"""Explicit, isolated Step 10 runner. Credentials are never command arguments.

Run from any directory; --env-file is the existing OpenLess seed .env.
This tool never launches/stops the application or uses native input/clipboard.
"""
import argparse
import datetime as dt
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import time


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kind", choices=["latency", "stress"])
    parser.add_argument("--env-file", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True, help="new evidence directory")
    parser.add_argument("--corpus", type=Path, required=True, help="latency: JSON; stress: WAV directory")
    parser.add_argument("--model-dir", type=Path, help="existing Qwen 1.7B Q6_K directory (stress only)")
    parser.add_argument("--rounds", type=int, default=2, help="latency corpus repetitions; stress is always 50")
    parser.add_argument("--variants", default="low,low+cache,none+cache", help="latency variants; direct:low is process-local direct routing")
    parser.add_argument("--observe-pid", type=int, help="optional read-only RSS sampling of the existing app")
    args = parser.parse_args()
    if args.rounds < 1 or (args.kind == "stress" and not args.model_dir):
        parser.error("positive rounds and an existing stress model directory are required")
    app = Path(__file__).resolve().parent.parent
    if not (app / "src-tauri/Cargo.toml").is_file():
        parser.error("install this runner in openless-all/app/scripts")
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    env = os.environ.copy()
    values = {}
    for line in args.env_file.read_text().splitlines():
        if not line.strip() or line.lstrip().startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        values[key.strip()] = " ".join(shlex.split(value, comments=True))
    for dest, key in [
        ("OPENLESS_AB_BASE_URL", "OPENLESS_LLM_BASE_URL"),
        ("OPENLESS_AB_API_KEY", "OPENLESS_LLM_API_KEY"),
        ("OPENLESS_AB_MODEL", "OPENLESS_LLM_MODEL"),
    ]:
        if not values.get(key):
            raise ValueError("missing configuration key: " + key)
        env[dest] = values[key]
    if env["OPENLESS_AB_MODEL"] != "gpt-6-luna":
        raise ValueError("the comparison must preserve the selected gpt-6-luna model")
    env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1,localhost"
    env["RUSTC_WRAPPER"] = str(app / "scripts/rustc-macos-proc-macro-wrapper.sh")
    with (output / "run.log").open("w") as log:
        if args.kind == "latency":
            env["OPENLESS_AB_TRANSCRIPTS"] = str(args.corpus.resolve())
            env["OPENLESS_LATENCY_RESULTS"] = str(output / "latency.jsonl")
            env["OPENLESS_LATENCY_ROUNDS"] = str(args.rounds)
            env["OPENLESS_LATENCY_VARIANTS"] = args.variants
            command = ["cargo", "test", "-p", "openless-core", "--lib", "--locked", "bench_step10_polish_latency", "--", "--ignored", "--nocapture", "--test-threads=1"]
            result = subprocess.run(command, cwd=app, env=env, stdout=log, stderr=subprocess.STDOUT)
            status = result.returncode
        else:
            command = ["cargo", "test", "--no-run", "--example", "pipeline-stress", "--features", "pipeline-stress-fixture", "--locked", "--message-format=json"]
            compile_run = subprocess.run(command, cwd=app / "src-tauri", env=env, stdout=subprocess.PIPE, stderr=log, text=True)
            log.write(compile_run.stdout)
            if compile_run.returncode:
                return compile_run.returncode
            artifacts = []
            for line in compile_run.stdout.splitlines():
                try:
                    value = json.loads(line)
                except ValueError:
                    continue
                if value.get("reason") == "compiler-artifact" and value.get("target", {}).get("name") == "pipeline-stress" and value.get("executable"):
                    artifacts.append(value["executable"])
            if len(artifacts) != 1:
                raise RuntimeError("expected exactly one manual stress executable")
            env["OPENLESS_STRESS_OUTPUT"] = str(output / "stress-50")
            env["OPENLESS_STRESS_MODEL_DIR"] = str(args.model_dir.resolve())
            env["OPENLESS_STRESS_WAV_DIR"] = str(args.corpus.resolve())
            started = time.monotonic()
            process = subprocess.Popen(artifacts, cwd=app, env=env, stdout=log, stderr=subprocess.STDOUT)
            with (output / "rss-samples.jsonl").open("w") as samples:
                while True:
                    pids = str(process.pid)
                    if args.observe_pid:
                        pids += "," + str(args.observe_pid)
                    stat = subprocess.run(["ps", "-o", "pid=,rss=,vsz=,etime=", "-p", pids], capture_output=True, text=True)
                    rows = []
                    for line in stat.stdout.splitlines():
                        fields = line.split()
                        if len(fields) >= 4:
                            rows.append(dict(pid=int(fields[0]), rss_kib=int(fields[1]), vsz_kib=int(fields[2]), etime=fields[3]))
                    samples.write(json.dumps(dict(elapsed_s=time.monotonic()-started, at=dt.datetime.now(dt.timezone.utc).isoformat(), processes=rows)) + "\n")
                    samples.flush()
                    if process.poll() is not None:
                        break
                    time.sleep(0.2)
            status = process.returncode
    (output / "exit.json").write_text(json.dumps(dict(exit_code=status, command=command), indent=2))
    print("Evidence:", output, "exit:", status)
    return status


if __name__ == "__main__":
    sys.exit(main())
