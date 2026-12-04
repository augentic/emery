# Order export: an amendment waiting to be built

Look at this example **after `specify`, before `build`**. `current/` represents the target repository at the proposal's base commit. Its [running code](current/exports.mjs) offers CSV and JSON; its `spec/` directory describes exactly that. `proposed/` represents Emery's staging area **outside** the target. It has the same two document names, but no code: the change hasn't been implemented.

| Document | Current, beside the code | Proposed, not yet built |
| --- | --- | --- |
| **Behaviour** | [spec.json](current/spec/spec.json): CSV (`REQ-001`), JSON (`REQ-002`), export permission (`REQ-003`). | [spec.json](proposed/spec.json): no CSV; JSON now reports the count; permission is unchanged. |
| **Design** | [design.json](current/spec/design.json): the JSON response is an object with an `orders` array (`ADR-001`). | [design.json](proposed/design.json): the same decision now specifies an integer `orderCount` alongside `orders`. |

**What the operator supplied:** “Retire CSV order export. Keep JSON export and its authorization. Show how many orders were exported.” A design note adds: “Return the count as an integer named `orderCount` alongside `orders`.”

Both proposed documents are **complete**, not patches. Silence in a source is not a deletion: the permission requirement is carried into the proposal verbatim. The explicit withdrawal is why `REQ-001` is absent. To see the amendment from the Emery repo root:

```sh
git diff --no-index design/order-export/current/spec design/order-export/proposed
```

Exit status 1 means differences were found. Read the two JSON diffs together: removing `REQ-001` supplies the **old** CSV route and its successful-download scenario; changing `REQ-002` supplies the new behaviour; changing `ADR-001` supplies its wire format. Neither side needs a `plan.json`. Whether `build` must edit a shared handler or remove a separate CSV handler depends on the code, not on the proposal.

**What `build` would do:** check that the proposal's base commit is still current; remove CSV from the handler, implement the count, and retain shared authorization. Verify an authorized caller cannot export CSV, JSON counts the orders actually returned (including zero), and a denied caller gets no orders. On success, the updated code, tests and proposed document pair become current in one commit. On failure the current pair stays put.

This is a hand-written illustration of [RFC 0001](../0001-amendment-first-builds.md), not a capture from the released CLI. The directory names show the two locations; in a real run Emery binds staging to the target and exact base commit. Run `node --test design/order-export/current/exports.test.mjs` (Node 22+) to check the **baseline**, including that CSV still works and JSON has no count.

## Run the two-amendment acceptance journey

From the Emery repository root, with the project's Rust toolchain and `wasm32-wasip3` target installed, Git and Node 22+ on `PATH`:

```sh
cargo test --locked --test journey -- --nocapture
```

The [driver](../../tests/journey.rs) seeds a disposable Git repository from `current/` and serves its handler on loopback. It runs the real Emery command guest under `omnia_test::host` with local scripted adapters and model answers: no operator repository, remote registry or model credentials. `proposed/` is read only by the assertions.

The command exits nonzero at the first unmet expectation. Later steps have **not been reached**; a red run is not a pass. See [the journey notes](../../tests/journey/README.md) for the phases. The default nextest profile excludes only this test binary until [#425](https://github.com/augentic/emery/issues/425) makes it a required check.
