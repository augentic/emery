# target.build

Implement one proposal's assignment in the lent project tree, as a Markdown stand-in for the code a real target would write.

## Inputs

- `$WORKSPACE` — the project tree, lent writable. Read it through the workspace tools; write it through this call's `write_files` tool, one or more files per call, each created or replaced whole, at a `/`-separated path relative to `$WORKSPACE`, and change within a file through `edit_files`. Every file you write goes beneath it. `build/README.md` is in the tree before you start; it is not yours to write.
- **The operations** — each record the proposal adds, changes, or retires, by id, with the record as the base held it for a change or a retirement.
- **The kept records** — the records the proposal leaves as they were, which must stand. Verification judges each kept requirement. It also judges each kept decision when the proposal adds, changes or retires a definition.
- **The proposed specification, design, and contracts** — the whole specification the proposal makes current, for reference. The operations are the work.

Nothing outside `$WORKSPACE` is reachable. Never write `spec/`: the engine writes the documents. Implement the whole assignment in one pass.

## What to write

The tree holds `build/index.md`, one line per requirement the tree implements, and one `build/<REQ-NNN>.md` per requirement, each giving the requirement's subject, how the behaviour is satisfied, and each scenario's `WHEN` and `THEN` quoted from the specification.

- **Add** a requirement: write its file and add its line to the index.
- **Change** a requirement: rewrite its file to the proposed record.
- **Retire** a requirement: remove its file through `delete` and its line from the index.
- **Add** or **change** a decision or a definition contract: write `build/<ADR-NNN>.md` or `build/<CON-NNN>.md` naming it and what it fixes. **Retire** one: remove its file through `delete`.
- **Honour** an added or changed definition: in the file of each requirement it applies to (every requirement for a definition that names none), name the contract's id beside the scenarios and quote the definition's values those scenarios rely on, as the definition states them.
- **Recorded examples** (`emery-example/1`) are not definitions. Do not write a file for an example or quote it beside a scenario. If an example replaces a definition, remove the old definition's file. Retiring an example needs no file change.

Leave every other file as it stands. Never write outside `build/`.

## Report

Answer with one JSON object:

- `covered` — each id of the assignment the tree now satisfies, once each. Leave an id out rather than claim what the tree does not hold.
- `written` — the files the tools wrote, once each, as a `/`-separated path relative to `$WORKSPACE`, and no file the tree does not hold; one you leave out is added for you.

```json
{
  "covered": ["REQ-001"],
  "written": ["build/index.md", "build/REQ-001.md"]
}
```
