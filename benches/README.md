# Benchmark

`benches/run.sh` prints the numbers in the main README. It takes less than a minute and needs no network.

- **One call** starts each program 200 times with the same hook JSON on stdin and waits until it ends, as an agent does. The programs take turns, so that whatever else the computer does slows all of them down. `/usr/bin/true` shows how much of the time goes to starting any program at all.
- **`python_hook.py`** is a hook as people write it in Python: read the JSON, search for 12 patterns. It knows far less than cmdgate.
- **Text that is made to be slow** goes through all built-in rules inside of one process, 64 KiB at a time. `crates/cmdgate-core/tests/hostile.rs` has many more shapes.
- **The pattern `^(a+)+$`** is the classic trap for engines that go back in the text. Python gets a text that is a thousand times shorter, and is stopped after five seconds.
- **Peak memory** is the maximum resident size that `/usr/bin/time` reports.

Times depend on the computer and on what else it is doing. Compare the rows with each other.
