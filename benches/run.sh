#!/usr/bin/env bash
# Measures cmdgate and prints Markdown. Takes less than a minute, needs no network.
# See benches/README.md.
#
#   benches/run.sh                  build a release binary and measure it
#   CMDGATE=/path/to/cmdgate ...    measure this one instead
#   PYTHON=/path/to/python ...      the Python to compare with
set -euo pipefail
export LC_ALL=C
cd "$(dirname "$0")/.."

if [[ -z ${CMDGATE-} ]]; then
  cargo build --release --locked --quiet
  CMDGATE=$PWD/target/release/cmdgate
fi
python=${PYTHON:-$(command -v python3)}
out=$(mktemp -d "${TMPDIR:-/tmp}/cmdgate-bench.XXXXXX")
trap 'rm -rf "$out"' EXIT
# Your own configuration must not change the numbers.
export HOME=$out XDG_CONFIG_HOME=$out/config XDG_STATE_HOME=$out/state

echo "### One call"
echo
"$python" benches/latency.py "$CMDGATE" "$python"

echo
echo "### Text that is made to be slow"
echo
echo "| Command line | Rules only, median |"
echo "| --- | ---: |"
"$CMDGATE" bench --runs 100 --json | "$python" -c '
import json, sys
for row in json.load(sys.stdin)["results"]:
    if row["name"].startswith("rules only: "):
        name = row["name"].removeprefix("rules only: ")
        print("| {} | {:.3f} ms |".format(name, row["median_ms"]))'

# What `python_hook.py` would do with a deny rule that somebody wrote without care.
pattern='^(a+)+$'
printf "[[deny]]\nid = 'careless'\npattern = '%s'\n" "$pattern" >"$out/rules.toml"
text=$(printf 'a%.0s' {1..50000})!
seconds() {
  "$python" -c '
import subprocess, sys, time
start = time.perf_counter()
try:
    subprocess.run(sys.argv[1:], timeout=5, stdout=-3, stderr=-3)
    print(f"{(time.perf_counter() - start) * 1000:.1f} ms")
except subprocess.TimeoutExpired:
    print("stopped after 5 s")' "$@"
}
echo
echo "### The pattern \`$pattern\`"
echo
echo "| Program | Text | Time |"
echo "| --- | --- | ---: |"
echo "| cmdgate | 50,000 \`a\` and a \`!\` | $(seconds "$CMDGATE" test --rule-file "$out/rules.toml" --cmd "$text") |"
echo "| Python \`re\` | 40 \`a\` and a \`!\` | $(seconds "$python" -c "import re; re.search('$pattern', 'a' * 40 + '!')") |"

# Peak resident memory in MB.
peak_rss() {
  case $(uname) in
  Darwin) /usr/bin/time -l "$@" 2>&1 >/dev/null | awk '/maximum resident/ { printf "%.1f", $1 / 1048576 }' ;;
  *) /usr/bin/time -f 'rss %M' "$@" 2>&1 >/dev/null | awk '/^rss/ { printf "%.1f", $2 / 1024 }' ;;
  esac
}
echo
echo "- Peak memory: $(peak_rss "$CMDGATE" check --cmd 'cargo test') MB, and $(peak_rss "$CMDGATE" check --cmd "${text}") MB for 50,000 characters"
echo "- Binary: $(($(wc -c <"$CMDGATE") / 1024)) KB, $("$CMDGATE" --version), $(uname -sm), Python $("$python" -c 'import platform; print(platform.python_version())')"
