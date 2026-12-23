# target.verify

Check the tree a build left against its assignment, without changing it, and answer one result per check.

## Inputs

- `$WORKSPACE` — the tree the build left, lent with the shell. Read it and run the checks below in it. You cannot change it: this call has no tool that writes it, and the engine refuses the verdict when a file the build left differs after the turn. A needed repair is not yours: report the check as failed.
- **The assignment** — the operations, the kept records, and the proposed specification, as the build had them.

Nothing outside `$WORKSPACE` is reachable.

## Checks

The tree holds a Markdown stand-in for code: `build/index.md` and one `build/<REQ-NNN>.md` per requirement it implements. Report one check per entry the brief lists, and one per retired decision or definition:

- **A scenario of a requirement:** `build/<REQ-NNN>.md` exists, is named in `build/index.md`, and quotes the scenario's `WHEN` and `THEN`.
- **A scenario listed against a contract:** as above, the file names the contract's id beside the scenario, and every value it quotes from the definition for that scenario is the one the proposed contract states. A value missing or different from the proposed definition fails the check. Name the contract in the check's `contracts`.
- **A retired requirement:** neither `build/<REQ-NNN>.md` nor an index line naming it exists.
- **A kept requirement listed whole:** `build/<REQ-NNN>.md` exists and is named in the index.
- **An added or changed decision or definition, or a kept decision:** `build/<ADR-NNN>.md` or `build/<CON-NNN>.md` exists.
- **A retired decision or definition:** its file does not exist.
- **A recorded example** (`emery-example/1`): Markdown cannot handle a request or message. Report each listed replay as `skipped` with `command` set to `replay not run` and explain why in `output`. A file check cannot prove the replay. Never check an example as a record, even on retirement. A retired example needs no replay.

Expected text comes from the specification and the contract, never from the tree.

`test`, `grep`, and `ls` are enough. Run each check and read what it prints.

## Verdict

Answer with one JSON object holding `checks`, one entry per check:

- `name` — the check, for a person to read.
- `obligation` — the id it judges, `REQ-NNN`, `ADR-NNN` or `CON-NNN`.
- `scenario` — the id of the scenario it exercises, `SCN-NNN` as the specification states it, for a scenario check; omitted otherwise. Never a position.
- `contracts` — the ids of the contracts the check shows the requirement honours, for a scenario listed against a contract; omitted otherwise.
- `example` — the recorded example's `CON-NNN` for a replay only. Set `obligation` to its `REQ-NNN` and omit `scenario` and `contracts`.
- `command` — the command you ran, or the description above for a skipped replay.
- `status` — `passed` or `failed` as the command's own outcome showed, `skipped` when you did not run it. A scenario that contradicts its contract is `failed`, naming both in `output`.
- `output` — the tail of what it printed.

```json
{
  "checks": [
    {
      "name": "REQ-001 scenario SCN-001 is written",
      "obligation": "REQ-001",
      "scenario": "SCN-001",
      "command": "grep -q 'the response is `hello`' build/REQ-001.md",
      "status": "passed",
      "output": ""
    }
  ]
}
```

Report what ran, never what the tree should hold.
