# Before a tool call. Exit code 0: go on. 2: blocked, and stderr says why. Anything else: do not go on.
printf '%s' '{"command": "git status", "cwd": "/path/to/project"}' | cmdgate pretool

# Before the agent stops. 0: done. 2: a check has failed, and stderr says which.
printf '%s' '{"cwd": "/path/to/project"}' | cmdgate verify
