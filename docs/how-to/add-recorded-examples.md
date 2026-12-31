# Add recorded examples to a change

This guide shows how to turn a request captured from a running service into a [recorded example](../explanation/builds.md#recorded-examples) and add it to an open change with `emery change <number> --example <file>`. No source adapter runs and no model is asked, so the example is saved exactly as you wrote it.

## Contents

- [Before you start](#before-you-start)
- [1. Capture the exchange](#1-capture-the-exchange)
- [2. Write the example file](#2-write-the-example-file)
- [3. Add it to the change](#3-add-it-to-the-change)
- [4. Review the change](#4-review-the-change)
- [Fix a refused file](#fix-a-refused-file)
- [See also](#see-also)

---

## Before you start

You need an open change for the target, and the ID of the requirement the example proves. Find the change's number with `emery change --list`, and the requirement with `emery show spec`, or with `emery show change <number>` for one the change adds (`REQ-NEW-1`).

This guide adds an example to change 3, for `REQ-002`, the order export's JSON download.

## 1. Capture the exchange

Record one request and the reply the service gave, with any tool you use. For example:

```bash
curl -s -i -H 'x-operator: alice' http://localhost:8080/orders/export/json
```

```text
HTTP/1.1 200 OK
content-type: application/json

{"orders":[{"id":"A-1"},{"id":"A-2"}],"orderCount":2}
```

Keep only what the example must hold. A header the example does not name is not compared, so drop headers that change on every run, such as dates. A body the example names must match whole, so leave `body` out of a reply whose body holds values that change on every run, such as generated IDs.

## 2. Write the example file

Write each exchange as one entry of a JSON array, in the [example file format](../reference/adapters.md#example-files). The `example` object is the version 1 format a source would state.

```json
[
  {
    "requirement": "REQ-002",
    "name": "Two orders exported",
    "description": "Alice exports her two visible orders as JSON.",
    "example": {
      "when": {"request": {"method": "GET", "path": "/orders/export/json",
                           "headers": {"x-operator": "alice"}}},
      "then": {"response": {"status": 200,
                            "body": {"orders": [{"id": "A-1"}, {"id": "A-2"}], "orderCount": 2}}}
    }
  }
]
```

Save it as `examples/export.json` in the project. The path must be beneath the directory you run `emery` from. To seed stored records or upstream replies the request depends on, add `given` as the [format](../reference/adapters.md#recorded-examples) describes.

## 3. Add it to the change

```bash
emery change 3 --example examples/export.json
```

```text
refined change 3 for target shop
  authored at 9f8e7d6c
  1 change: add CON-NEW-2
  review it with `emery show change 3`
```

Each entry becomes a contract under a placeholder above the change's own, here `CON-NEW-2`. One work item names every contract the run adds. The change's other edits stay as they were. Repeat `--example` to add several files in one run.

## 4. Review the change

```bash
emery show change 3
```

The review lists the example as an added contract, numbered above the highest contract ID the target has held. `REQ-002` leaves the list of unproven requirements. Approve it as any change, by building the proposal ID the review prints. The build replays the example, and a replay that does not match fails the verdict.

## Fix a refused file

A file at fault saves nothing and is refused with `proposal-unresolved`. The message names each entry by file and position:

```text
error[proposal-unresolved]: the example files leave the change unresolved, so nothing was saved:
- `examples/export.json` entry 2 names `REQ-001`, which the change retires
  hint: correct each example file entry the message names, then run `emery change <number> --example <file>...` again
```

- **A requirement neither current nor added by the change:** check the ID with `emery show change <number>`.
- **A requirement the change retires:** an example cannot name it. Name another requirement, or drop the retirement first.
- **`is not a recorded example`:** the `example` object breaks the [format](../reference/adapters.md#recorded-examples). The message names the field.
- **`is not an example entry` or `is not a JSON object`:** the entry is not an object, or it holds a field the format lacks or misses one it needs.
- **`is not a JSON array of examples` or `lists no example`:** the file is not a JSON array, or the array is empty.

A credential in an entry is refused with `secret-detected`, naming the contract it would become. Remove it from the file.

---

## See also

- [`emery change`](../reference/cli/change.md#numbered-changes) — the `--example` option.
- [Recorded examples](../explanation/builds.md#recorded-examples) — why a build is judged by examples its builder did not write.
- [Example files](../reference/adapters.md#example-files) — the file format.
