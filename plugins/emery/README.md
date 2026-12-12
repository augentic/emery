# Emery Agent Plugin

This directory contains the `/emery:*` plugin, providing thin slash-command wrappers around the `emery` CLI for proposing specifications and building software from a coding agent. It is an [Agent Plugins](https://agent-plugins.org) 1.0.0 package: `plugin.json` at its root and one [Agent Skills](https://agentskills.io) directory per skill under `skills/`. Agents that load the format, such as Cursor, Claude Code, and Codex, load it unchanged.

## Skills

Every skill is an invoke-and-relay wrapper: it checks for missing arguments, invokes the corresponding `emery` CLI command, and displays the output verbatim. All synthesis, validation, and Git operations live in the `emery` binary. Each skill is self-contained: it carries the error codes and tracing guidance its verb needs, since a skill loads only when it is invoked.

| Skill | Command | Description |
| --- | --- | --- |
| [specify](skills/specify/SKILL.md) | `/emery:specify` | Propose a target's next `spec.json` and `design.json` from its sources, stage them for the target, and offer `emery show amendment` (`emery specify`) |
| [build](skills/build/SKILL.md) | `/emery:build` | Build the proposal staged for the target and verify it read-only (`emery build`) |

## Previewing a skill locally

Load the working-tree plugin directory in your agent to test changes before bumping the plugin version:

```bash
cursor-agent --plugin-dir plugins/emery
# or: claude --plugin-dir plugins/emery
```

To test `/emery:specify` end to end in a project whose `emery.toml` names a `[target]`:

1. Edit a source file or documentation file in the project.
2. Run `/emery:specify emery:documentation@<version> --config` in the agent session.
3. Verify that the skill confirms the CLI is installed, runs `emery specify`, relays the target, the base commit, and the proposal ID, and offers `emery show amendment` without committing anything.

---

## Prior versions

The `v1` delivery workflow (`plan`, `refine`, `execute`, `status`, `finalize`, and the `system-*` loop) is archived at Git tag [`v1`](https://github.com/augentic/emery/tree/v1).
