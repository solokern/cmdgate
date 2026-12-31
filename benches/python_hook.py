"""A PreToolUse hook as people write it in Python: a dozen patterns, and nothing else."""

import json
import re
import sys

DENY = [
    r"\brm\s+(-\w+\s+)*-\w*[rf]\w*\s+(/|~|\$HOME)(\s|$)",
    r"\bgit\s+push\b.*(--force|-f)\b.*\b(main|master)\b",
    r"\bgit\s+reset\s+--hard\b",
    r"\bgit\s+clean\s+-\w*f",
    r"\b(DROP|TRUNCATE)\s+(TABLE|DATABASE)\b",
    r"\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(ba|z)?sh\b",
    r"\b(cat|less|head|tail|grep|cp|scp)\b.*\.env\b(?!\.example)",
    r"\.ssh/|\.aws/|\.gnupg/|\.netrc|\.pgpass",
    r"\.(pem|key|tfstate)\b",
    r"\bchmod\s+(-R\s+)?0?777\b",
    r"^\s*sudo\b",
    r"^\s*(env|printenv|export -p)\s*(\||$)",
]

payload = json.load(sys.stdin)
command = payload.get("tool_input", {}).get("command", "")
for pattern in DENY:
    if re.search(pattern, command, re.IGNORECASE):
        print(f"blocked by {pattern}", file=sys.stderr)
        sys.exit(2)
