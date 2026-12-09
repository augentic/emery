# RFC 0004: Build Omnia applications from reviewed GitHub issues

**Status: draft for discussion, not a shipped workflow.** Keep `/draft → /implement → /merge` as the workflow a maintainer sees in Delta. For an Emery-managed Omnia application, let Emery run the work from specification to verified candidate. The skills present choices and results; they do not decide what Emery may build or certify. The existing PR workflow takes over when the maintainer asks to submit.

An issue describes a change and can close when it ships. A specification describes what callers can rely on afterwards, including promises the next change must keep. Neither replaces the other. Runtime maintenance, tooling and work without a managed application specification stay on the ordinary Omnia path.

![Delta skills and an optional ACP client enter the same Emery workflow. Emery checks the approved amendment before the adapter builds it, verifies the candidate and hands it to the PR workflow for a separate merge decision.](0004-reviewed-omnia-changes.svg)

## One workflow, several ways to use it

| Who | What they own |
| --- | --- |
| Maintainer and client | The maintainer decides. A Delta skill explains tradeoffs, asks for a decision about a specific proposal and presents the result. It can give detailed editorial guidance without implementing the checks itself. |
| Emery | The operations shared by the clients: propose the change, write its issue when authorized, check the approved proposal is still eligible, assign work and decide the verdict from evidence for the exact candidate. These rules must hold even if a caller omits a check. |
| Adapters | Source adapters extract evidence; the Omnia target adapter implements the assignment and reports individual check outcomes. Neither sets the acceptance bar, waives a missing check or authorizes publication. |
| GitHub and the repository's PR workflow | GitHub holds issues, board state, PRs and reviews. The repository's existing workflow submits work and follows CI and review findings. The maintainer decides whether to merge. |

The first client is a thin Delta skill calling Emery through its CLI. In parallel, explore exposing the same operations through the Agent Client Protocol (ACP) v2 in an editor that supports it. The editor could show progress, collect the maintainer's answer or cancel a turn. It needs neither a second planner nor its own approval rules. The skill does not call through ACP, and the pilot does not depend on it. This tests [RFC 0002's one-engine design](0002-acp-agent.md#one-binary-one-engine-two-transports), not a protocol requirement for Delta.

## One operation writes the issue

Use Omnia's `/draft` convention: the visible issue explains the problem, fix and open decisions; the collapsed instructions hold scope and **Accepted when**. GitHub owns the issue, its dependencies and its place on the board. An issue can start with a question before there is enough evidence to specify a change.

Once the intent is clear, `specify` proposes an amendment to the target's behaviour and binding design choices. Emery's shared issue-writing operation presents that amendment in the Omnia issue format and links the relevant requirements and decisions to the acceptance criteria. `/draft` invokes it; another client can invoke it under the same destination and write authorization. Documentation, release notes and repository checks remain delivery criteria, not permanent requirements of the application.

Use [RFC 0003's GitHub projection](0003-github-roadmap.md#what-emery-writes) as the basis for that operation, not as a competing writer. The issue format changes for Omnia; the rule against importing edits to the issue as specification changes does not. Regrouping cards changes the board. Changing a product promise goes through `specify`. If two outcomes must ship independently, give each its own amendment.

## One approval for implementation

In `/implement`, the client shows one plan: the target, the proposal and base it describes, what changes, what must still hold, and how each acceptance criterion will be checked. The maintainer approves implementation of **that plan**. The client passes that decision to Emery, not a command to build whatever is staged.

Suppose a maintainer reviews amendment A, then another session stages B before the maintainer chooses **Build**. Emery must refuse the request for A without dispatching the adapter. It must not build B on A's approval. The same rule applies if the base changes. Show what is stale and ask for review of the replacement; neither a board status nor a second prompt for the old plan resolves the mismatch.

When the approved amendment is still eligible, the Omnia target adapter receives it rather than the issue prose as a second assignment. Emery judges the reported checks from a clean copy of the private candidate containing the code, tests and specification, as in [RFC 0001](0001-amendment-first-builds.md#build-and-failure-semantics). Its handoff accounts for the issue's delivery criteria as well: a failed or missing required result is reported, never treated as a pass. Clients display that evidence rather than inferring success from a model's summary.

## One verifiable handoff

The boundary still to prove is between [Emery's private candidate](../docs/reference/cli/build.md) and Omnia's `/merge`. A successful build does not change the operator's checkout or publish a branch. The handoff identifies the issue and approved proposal, the base and candidate commits, and the observed result for each acceptance criterion. `/merge` consumes that handoff rather than asking another agent to recreate the change. Leave PR monitoring, CI triage and repair with the existing publishing workflow; they need not move into Emery to make its clients thin.

The PR links the issue and implementation discussion and shows which checks ran on which commit. If signing, rebasing or repairing produces a different PR head, the earlier verdict describes only the earlier commit: verify the new head against the approved obligations. A repair that changes an obligation goes back to planning. Build approval does not authorize submission; invoking `/merge` authorizes submission for review, not the final merge. This agreement does not depend on a particular [Delta integration or transport](0002-acp-agent.md#using-emery-from-delta).

## Pilot: one issue, one amendment, one candidate

Use the [order-export scenario](order-export/README.md) on an Emery-managed Omnia app. The maintainer should be able to start at one issue and find evidence on the PR head for three distinct claims:

| Claim | Evidence the reviewer should see |
| --- | --- |
| CSV export is retired. | A caller who previously could export CSV can no longer do so on the old route. |
| JSON export reports the count. | An authorized caller gets the orders and an integer `orderCount` matching the returned list, including zero for an empty list. |
| Export permission still holds. | A denied caller receives no orders. |

Run the pilot through a thin Delta skill. Try both refusals: supersede A with B before approving A (no build), then deliberately leave CSV working in a build of an eligible amendment (no verified handoff). For the passing case, follow the issue to the evidence on the actual PR head. None of these outcomes should depend on a skill remembering to perform an eligibility or verification check.

Judge the ACP v2 experiment independently: can the maintainer inspect and approve the same amendment through the editor, receive the same stale-proposal refusal, and inspect the same candidate's evidence as through the CLI? If that requires copying an engine rule into the client, the two are not yet front ends to the same workflow.

Then give a smaller model and a stronger one the same base, amendment, Omnia adapter and checks. Compare verified successes, cost per accepted change and maintainer rework. Smaller models are worth adopting if the evidence supports them; the acceptance bar stays the same.
