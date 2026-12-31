"""Times whole processes, the way an agent starts a hook. Called by run.sh."""

import json
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROUNDS = 200
PAYLOAD = json.dumps(
    {
        "session_id": "0",
        "cwd": "/tmp",
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "cd web && npm test -- --watch=false 2>&1 | tail -40"},
    }
).encode()


def measure(argv: list[str]) -> float:
    start = time.perf_counter()
    subprocess.run(argv, input=PAYLOAD, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return (time.perf_counter() - start) * 1000


def main() -> None:
    cmdgate, python = sys.argv[1:]
    hook = str(Path(__file__).with_name("python_hook.py"))
    programs = {
        "`/usr/bin/true`, a program that does nothing": ["/usr/bin/true"],
        "**`cmdgate pretool`**": [cmdgate, "pretool"],
        "[`python_hook.py`](benches/python_hook.py), 12 patterns": [python, hook],
    }
    times: dict[str, list[float]] = {name: [] for name in programs}
    # They take turns, so that whatever else the computer does slows all of them down.
    for number in range(ROUNDS + 5):
        for name, argv in programs.items():
            took = measure(argv)
            # The first ones read the programs from disk.
            if number >= 5:
                times[name].append(took)
    print("| Hook | Fastest | Median | 95th percentile |")
    print("| --- | ---: | ---: | ---: |")
    for name, took in times.items():
        p95 = statistics.quantiles(took, n=20)[-1]
        print(f"| {name} | {min(took):.1f} ms | {statistics.median(took):.1f} ms | {p95:.1f} ms |")


main()
