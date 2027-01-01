# Order export: an amendment waiting to be built

Look at this example **after `change` and its review, before `build`**. `current/` represents the target repository at the proposal's base commit. Its [running code](current/exports.mjs) offers CSV and JSON; its `spec/` directory describes exactly that. `proposed/` represents the complete proposal the change's review shows, which lives **outside** the target. It has the same three document names, but no code: the change hasn't been implemented.

| Document | Current, beside the code | Proposed, not yet built |
| --- | --- | --- |
| **Behaviour** | [spec.json](current/spec/spec.json): CSV (`REQ-001`), JSON (`REQ-002`), export permission (`REQ-003`). | [spec.json](proposed/spec.json): no CSV; JSON now reports the count; permission is unchanged. |
| **Design** | [design.json](current/spec/design.json): the JSON response is an object with an `orders` array (`ADR-001`). | [design.json](proposed/design.json): the same decision now specifies an integer `orderCount` alongside `orders`. |
| **Contracts** | [contracts.json](current/spec/contracts.json): none. | [contracts.json](proposed/contracts.json): three [recorded examples](../../docs/explanation/builds.md#recorded-examples) the design note states: counts of two (`CON-001`) and zero (`CON-002`) for `REQ-002`, and a refused caller (`CON-003`) for the untouched `REQ-003`. |

**What the operator supplied:** “Retire CSV order export. Keep JSON export and its authorization. Show how many orders were exported.” A design note adds: “Return the count as an integer named `orderCount` alongside `orders`,” and the three examples agreed with the client before the build.

The three proposed documents are **complete**, not patches. Silence in a source is not a deletion: the permission requirement is carried into the proposal verbatim. The explicit withdrawal is why `REQ-001` is absent. To see the amendment from the Emery repo root:

```sh
git diff --no-index design/order-export/current/spec design/order-export/proposed
```

Exit status 1 means differences were found. Read the JSON diffs together: removing `REQ-001` supplies the **old** CSV download and its successful-download scenario; changing `REQ-002` supplies the new behaviour, its standing scenario keeping `SCN-001` and the two count scenarios numbered `SCN-002` and `SCN-003`; changing `ADR-001` supplies its wire format. Whether `build` must edit a shared handler or remove a separate CSV handler depends on the code, not on the proposal.

**What `build` would do:** check that the change still resolves to the approved proposal over the current commit; remove CSV from the handler, implement the count, and retain shared authorization. Verify an authorized caller cannot export CSV, JSON counts the orders actually returned (including zero), and a denied caller gets no orders, replaying each recorded example by its own check. On success, the updated code, tests and proposed documents become current in one commit. On failure the current specification stays put.

This is a hand-written illustration of an amendment before its build, not a capture from the released CLI. The directory names show the two locations; in a real run a change holds only the records it edits, and its review resolves them against the exact current commit into these complete documents. Run `node --test design/order-export/current/exports.test.mjs` (Node 22+) to check the **baseline**, including that CSV still works and JSON has no count.

## Run the acceptance journeys

From the Emery repository root, with the project's Rust toolchain and `wasm32-wasip3` target installed, Git and Node 22+ on `PATH`, and the kernel sandbox a model's worker runs in (Seatbelt on macOS, Landlock on Linux):

```sh
cargo test --locked --test journey -- --nocapture
```

The [driver](../../tests/journey.rs) runs the real Emery command guest under `omnia_test::host` with local scripted adapters and model answers, over the local change store and the shipped toolchain host: no operator repository, remote registry, network beyond loopback, or model credentials. Each journey seeds its own disposable Git repository and judges every result by Git and by running the committed code. `proposed/` is read only by the assertions.

- **`order_export`** seeds `current/` as it is and runs the two amendments above: CSV retired with the count added and three recorded examples, a wrong count refused by its example's replay though its own tests pass, then the count renamed under the same decision and its examples, with a failed verification, a candidate refused by the replay of the denial the rename leaves untouched, and a retry of the same approval. Every verification replays each recorded example its assignment requires (all three, for both amendments, since each keeps every requirement it leaves untouched) over the candidate, through the toolchain host in the copy it is lent, and compares what came back in code. A model reads only the other checks, from scripted answers.
- **`stored_change_journey`** runs two independent targets, each in its own repository:
  - **Order export with a response contract.** `current/` plus an inline contract for the JSON response. Two changes open side by side. The first is refined into CSV withdrawal, counts of two and zero and a revised contract, and is built at its fresh approval while the earlier approval is refused. The second change edits the same contract, so once the first lands it is refused, reconciled in place and reviewed again. Its old approval is stale. The first build's completion is interrupted after publication; after a later delivery, the same build command completes it without building again.
  - **A delivery tariff.** One contract row raised from 500 to 525 minor units, which quotation, charge and refund all depend on. The review shows the one-row diff and no reworded requirement. A build whose verification misses the refund check is refused, though its own tests pass and its refunds are wrong. A build with every consumer checked publishes.
- **`milestone_journey`** seeds `current/` and a change too large to build at once in the local store: the JSON export's count, the latest order and the total, a count definition for the first and the third, and a recorded example of the count. Under a plan of one requirement a milestone, the count is opened and built first. The second milestone opens only once it is published, after an interrupted carry is run again, and a candidate that drops the count is refused by the count example's replay, though its own tests pass. The larger change is then its own last milestone, widening the count definition, and the result branch holds what the undivided change proposed.

The command exits nonzero at the first unmet expectation. Later steps have **not been reached**; a red run is not a pass. See [the journey notes](../../tests/journey/README.md) for the phases. The journeys run in `make test` and the required `ci / Test` check.

To retry after publication yourself, run the same `emery build --change <number> --proposal <id>`. It finds the delivered commit on the result branch and only completes the change.
