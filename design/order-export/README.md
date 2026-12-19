# Order export: an amendment waiting to be built

Look at this example **after `change` and its review, before `build`**. `current/` represents the target repository at the proposal's base commit. Its [running code](current/exports.mjs) offers CSV and JSON; its `spec/` directory describes exactly that. `proposed/` represents the complete proposal the change's review shows, which lives **outside** the target. It has the same three document names, but no code: the change hasn't been implemented.

| Document | Current, beside the code | Proposed, not yet built |
| --- | --- | --- |
| **Behaviour** | [spec.json](current/spec/spec.json): CSV (`REQ-001`), JSON (`REQ-002`), export permission (`REQ-003`). | [spec.json](proposed/spec.json): no CSV; JSON now reports the count; permission is unchanged. |
| **Design** | [design.json](current/spec/design.json): the JSON response is an object with an `orders` array (`ADR-001`). | [design.json](proposed/design.json): the same decision now specifies an integer `orderCount` alongside `orders`. |
| **Contracts** | [contracts.json](current/spec/contracts.json): none. | [contracts.json](proposed/contracts.json): none; no source states a contract, so `change` adds none. |

**What the operator supplied:** “Retire CSV order export. Keep JSON export and its authorization. Show how many orders were exported.” A design note adds: “Return the count as an integer named `orderCount` alongside `orders`.”

The three proposed documents are **complete**, not patches. Silence in a source is not a deletion: the permission requirement is carried into the proposal verbatim. The explicit withdrawal is why `REQ-001` is absent. To see the amendment from the Emery repo root:

```sh
git diff --no-index design/order-export/current/spec design/order-export/proposed
```

Exit status 1 means differences were found. Read the JSON diffs together: removing `REQ-001` supplies the **old** CSV download and its successful-download scenario; changing `REQ-002` supplies the new behaviour, its standing scenario keeping `SCN-001` and the two count scenarios numbered `SCN-002` and `SCN-003`; changing `ADR-001` supplies its wire format. Whether `build` must edit a shared handler or remove a separate CSV handler depends on the code, not on the proposal.

**What `build` would do:** check that the change still resolves to the approved proposal over the current commit; remove CSV from the handler, implement the count, and retain shared authorization. Verify an authorized caller cannot export CSV, JSON counts the orders actually returned (including zero), and a denied caller gets no orders. On success, the updated code, tests and proposed documents become current in one commit. On failure the current specification stays put.

This is a hand-written illustration of an amendment before its build, not a capture from the released CLI. The directory names show the two locations; in a real run a change holds only the records it edits, and its review resolves them against the exact current commit into these complete documents. Run `node --test design/order-export/current/exports.test.mjs` (Node 22+) to check the **baseline**, including that CSV still works and JSON has no count.

## Run the two-amendment acceptance journey

From the Emery repository root, with the project's Rust toolchain and `wasm32-wasip3` target installed, Git and Node 22+ on `PATH`:

```sh
cargo test --locked --test journey -- --nocapture
```

The [driver](../../tests/journey.rs) seeds a disposable Git repository from `current/` and serves its handler on loopback. It runs the real Emery command guest under `omnia_test::host` with local scripted adapters and model answers: no operator repository, remote registry or model credentials. `proposed/` is read only by the assertions.

The command exits nonzero at the first unmet expectation. Later steps have **not been reached**; a red run is not a pass. See [the journey notes](../../tests/journey/README.md) for the phases. The journey runs in `make test` and the required `ci / Test` check.
