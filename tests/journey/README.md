# Reading an order-export journey run

Use the [command and prerequisites in the fixture](../../design/order-export/README.md#run-the-two-amendment-acceptance-journey). The checked-in data here drives test doubles; it is not a second implementation of `specify` or `build`.

| Phase | What must be observable |
| --- | --- |
| Baseline | The seed's own tests pass. Over HTTP, the same owner can export CSV and JSON, JSON has no count, and denied requests disclose nothing and never read orders. |
| A1–A2: propose and review | `specify --config .scratch/changes/first.toml` sends the intent text and design-note path to their configured adapters. The target is inherited from the project. The default summary names the seed and the three changed IDs. `show amendment` accounts for the retired CSV, changed JSON, and unchanged permission requirements and shows the new API decision. No ref moves. |
| A3: build and inspect | A new result ref points at a child of the seed. The diff changes exactly the handler, its tests and the two complete documents. Compare them to the oracle by stable ID. Run the committed tests **and** probe the committed handler: CSV is gone, JSON counts visible orders (including zero), and denial still holds. |
| C1: amend again | With the operator still at the seed, `specify --intent` renames `orderCount` to `exportedCount` under the same `ADR-001`, starting from the first result. |
| C2: fail verification | The controlled builder updates the tests for the rename but leaves the old field in the handler. A scripted failing verdict must surface as a build failure. The result ref and its reflog are unchanged, and `show design` still shows the first decision. |
| C3: retry | Bare `build`, without restaging, writes the corrected handler. The same ref advances exactly once to a child of the first result. `spec.json` is byte-identical; only the ADR's wire name changes. Repeat the Git, test and HTTP checks against the new commit. |
| C6: completed rerun | A final `build` neither dispatches work nor updates any ref. Every command leaves the local checkout and scratch origin unchanged. |

Only the **current** handler, tests and pair seed the target. Change inputs go into its ignored `.scratch/changes/`; adapter dispatch logs live under `.emery/script/`. The throwaway Git repository, adapter store and remote are separate from the developer's. Results are read by commit, not by switching the checkout. The controlled builder can write code and tests, never `spec/`.

## As the RFC lands

The journey assumes #418 will accept this seed on first use. If #418 defines an explicit verification step, add it here. Start with **no result ref**, not a manually labelled or bootstrapped repository. #419 defines result discovery. The driver learns the ref name from Git on first publication, not from a guessed branch name or from the receipt.

Pending #421, the review check uses today's `show` JSON contract: `document.changes` classifies **requirements**, including unchanged ones. `before` and `after` are statements; a retirement's `after` is null. `document.sections` identifies the changed design section and `document.design` contains its text. There is no ADR row or full retired record in that list. The journey checks the stable ADR ID in the summary and published pair. When #421 replaces this projection, check the retired route and successful CSV scenario directly in the review as well. The Git and HTTP checks do not depend on the review format.

`changes/` includes the two source inputs, their extracted evidence, and answers to today's synthesis turns. Update those answers as #420–#421 replace the synthesis and review contracts. #422 owns the scripted target's task shape; #423–#424 own verification, retry and the result receipt. #425 sets the pinned inline adapter and runs a separate first-party evaluation. Update those test doubles with their contracts, not the expected HTTP behaviour to match a broken result. Remove the exclusion in `.config/nextest.toml` when the journey becomes a release gate.
