# Reading an order-export journey run

Use the [command and prerequisites in the fixture](../../design/order-export/README.md#run-the-two-amendment-acceptance-journey). The checked-in data here drives test doubles; it is not a second implementation of `specify` or `build`.

| Phase | What must be observable |
| --- | --- |
| Baseline | The seed's own tests pass. Over HTTP, the same owner can export CSV and JSON, JSON has no count, and denied requests disclose nothing and never read orders. |
| A1–A2: propose and review | `specify --config .scratch/changes/first.toml` sends the intent text and design-note path to their configured adapters. The target is inherited from the project. The default summary names the seed and reads `3 changes: retire REQ-001, change REQ-002, change ADR-001`. `show amendment` lists exactly those operations against the seed: the old CSV route and its successful download, the JSON behaviour before and after (counts of two and zero), and `ADR-001` before and after (integer `orderCount`). The permission requirement appears in no operation and stands verbatim in the complete proposed pair, equal to `proposed/`. No ref moves. |
| A3: build and inspect | A new result ref points at a child of the seed. The diff changes exactly the handler, its tests and the two complete documents. Compare them to the oracle by stable ID. Run the committed tests **and** probe the committed handler: CSV is gone, JSON counts visible orders (including zero), and denial still holds. |
| C1: amend again | With the operator still at the seed, `specify --intent` renames `orderCount` to `exportedCount` under the same `ADR-001`, starting from the first result. |
| C2: fail verification | The controlled builder updates the tests for the rename but leaves the old field in the handler. A scripted failing verdict must surface as a build failure. The result ref and its reflog are unchanged, and `show design` still shows the first decision. |
| C3: retry | Bare `build`, without restaging, writes the corrected handler. The same ref advances exactly once to a child of the first result. `spec.json` is byte-identical; only the ADR's wire name changes. Repeat the Git, test and HTTP checks against the new commit. |
| C6: completed rerun | A final `build` neither dispatches work nor updates any ref. Every command leaves the local checkout and scratch origin unchanged. |

Only the **current** handler, tests and pair seed the target. Change inputs go into its ignored `.scratch/changes/`; adapter dispatch logs live under `.emery/script/`. The throwaway Git repository, adapter store and remote are separate from the developer's. Results are read by commit, not by switching the checkout. The controlled builder can write code and tests, never `spec/`.

## As the RFC lands

Start with **no result ref**. The existing grammar 11 pair is a valid base for staging (#419); first-use verification must judge the entire proposed pair against the candidate, including the untouched permission requirement. Do not seed a branch to simulate adoption.

A1 and A2 assert #421's change list. The [first experiment](../../design/0001-amendment-first-builds.md#first-experiment-does-the-reviewed-amendment-determine-the-verified-code) runs before A3's publication:

- **A3a: CSV left live.** The controlled builder writes `build/exports-csv-live.mjs`, which adds the count but keeps the CSV route. Every scripted check passes except CSV retirement (`REQ-001`); the journey checks that this is the only reason for refusal. The HTTP probe of the named candidate shows CSV still answering while JSON counts and denial hold. No ref moves.
- **A3: the corrected candidate.** The candidate the receipt names is checked as a result would be — the diff from the seed, both documents against the oracle, the committed tests, and the HTTP probe — before anything publishes it.

Each candidate and its outcomes are printed. A run today stops at A3's publication check, which #424 makes pass; the published commit must then be that candidate.

Translate the scripted answers in `changes/` to #420's turns without adding content; #422 owns the scripted target contract. Repeat the first experiment with the real first-party adapter (augentic/emery-adapters#225). Keep the full journey's publication, retry and result assertions intact for #424–#425; only then remove the exclusion in `.config/nextest.toml`.
