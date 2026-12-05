# Emery Cursor Plugin

This directory contains the `/emery:*` Cursor plugin, providing thin slash-command wrappers around the `emery` CLI for proposing specifications and building software inside Cursor.

## Skills

Every skill is an invoke-and-relay wrapper: it checks for missing arguments, invokes the corresponding `emery` CLI command, and displays the output verbatim. All synthesis, validation, and Git operations live in the `emery` binary.

| Skill | Command | Description |
| --- | --- | --- |
| [specify](skills/specify/SKILL.md) | `/emery:specify` | Propose a target's next `spec.json` and `design.json` from its sources, stage them for the target, and offer `emery show amendment` (`emery specify`) |
| [build](skills/build/SKILL.md) | `/emery:build` | Build and verify every slice of the sealed plan in waves onto the target's result branch `emery/<name>` (`emery build`) |

## Previewing a skill locally

Launch Cursor Agent against the working-tree plugin directory to test changes before bumping the marketplace version:

```bash
cursor-agent --plugin-dir plugins/emery
```

To test `/emery:specify` end to end in a project whose `emery.toml` names a `[target]`:

1. Edit a source file or documentation file in the project.
2. Run `/emery:specify emery:documentation@<version> --config` in the Cursor session.
3. Verify that the skill confirms the CLI is installed, runs `emery specify`, relays the target, the base commit, and the proposal ID, and offers `emery show amendment` without committing anything.

---

## Prior versions

The `v1` delivery workflow (`plan`, `refine`, `execute`, `status`, `finalize`, and the `system-*` loop) is archived at Git tag [`v1`](https://github.com/augentic/emery/tree/v1).
