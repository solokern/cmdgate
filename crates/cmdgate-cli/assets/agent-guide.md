## Command guard

`cmdgate` checks every command before it runs. A blocked call ends with exit code 2 and a message:

```text
cmdgate: blocked by secret-read (always on)
  why: `.env` holds credentials
  in: cat .env
  instead: Read a template such as .env.example. To see which names are set, ask the person.
```

- Do what `instead` says. Do not look for another spelling of the same command: quotes, variables, `sh -c` and `base64` are read too, and a way around a rule is still not what the person wants.
- `always on` has no exception. For any other rule, tell the person which one stopped you and why you need the command. Only they may change `config.toml` of cmdgate or `.cmdgate.toml`.
- `problem:` means that a configuration file is broken. Show the message to the person.
- `not done yet` after your last message comes from the checks of the project. Fix what they report, then stop again.
- To know beforehand: `cmdgate check --cmd '<command>'` runs nothing and answers with the same exit code.
