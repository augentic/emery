# RFC 0004: Emery judges the commit; the calling agent does the rest

**An idea on the whiteboard, not a plan or a record.** What is decided lives in issues, and the roadmap in the Goals #520 (build Omnia applications from reviewed GitHub issues) and #527 (let any agent build while Emery judges the commit). Each untested claim below names the issue that tests it.

## The idea

Emery does two things an agent cannot be trusted to do for itself. It keeps the specification as the record, and it decides from checks on one exact commit whether that commit meets its obligations. Everything else belongs to the agent that calls it: the conversation, the issue, the pull request, and perhaps the build.

For an Omnia application Emery manages, a maintainer keeps the workflow they already see in Delta: `/draft → /implement → /merge`. Delta's agent runs Emery through a thin skill over its CLI. The skill presents choices and results. It never decides what Emery may build or certify.

An issue describes a change and can close when it ships. A specification describes what callers can rely on afterwards, including promises the next change must keep. Neither replaces the other.

![A maintainer's decisions pass through a thin Delta skill into Emery. Emery checks the approved amendment before the adapter builds it, judges the commit and hands it to the PR workflow for a separate merge decision.](0004-judge.svg)

## Who owns what

| Who | What they own |
| --- | --- |
| Maintainer | Every decision: which proposal to build, whether to submit, whether to merge. |
| Calling agent and its skill | Explaining tradeoffs, asking for a decision about one named proposal, and relaying results. It holds no rule of its own. |
| Emery | Proposing the change, checking the approved proposal is still the one staged, assigning the work, and deciding the verdict from evidence for the exact commit. These hold even if a caller omits a check. |
| Target adapter | Implementing the assignment and reporting each check. It sets no bar and waives nothing. |
| GitHub and the repository's `/merge` | Issues, the board, pull requests, CI and review. |

## One approval, one handoff

- **Approval names a proposal.** In `/implement` the agent shows one plan: the target, the proposal and its base, what changes and what must still hold. The maintainer approves that plan, and the agent passes the proposal's ID with the build. If another proposal is staged, or the base moved, Emery refuses before any adapter loads (#522). It never builds B on A's approval.
- **Evidence travels as data.** A client shows the checks Emery reports, never a model's summary of them. A failed verification must so carry its checks as data, as a passing build does (#523).
- **The handoff is a commit and its verdict.** A passing build leaves the verified commit on the target's local result branch. `/merge` submits that commit and does not ask another agent to recreate the change. A pull-request head that differs from the verified commit is verified again (#513). Approving a build does not authorize submission, and `/merge` does not authorize the final merge.

## Open questions

| Question | What settles it |
| --- | --- |
| Does Emery run from a Delta agent's terminal? Its model worker starts inside Delta's sandbox, and its staged proposal sits in `.emery/`, which Git ignores. | #521 |
| Can the calling agent build while Emery judges? The commit would descend from the proposal's base, leave `spec/` alone and pass the secret gate. Emery would write the pair and verify read-only. If such builds pass as often as the adapter's, Emery needs no build worker on that path. | #528, under #527 |
| Should every build re-check the requirements it leaves untouched? Today only a target's first build does. | #526 |
| Who writes the issue: an Emery operation built on `emery roadmap`, or the draft skill working from the proposal Emery prints? Either way a tracker is a destination, never a source. | #529 |
| Can a pull-request head be judged in CI with no model? The checks that judged each requirement would have to be kept and re-run. | Waits for #526. No issue yet. |
| Is a smaller build model good enough at the same bar? | #432. Whether its training waits for #528 is a decision on #527. |

Not pursued: an editor thread over the Agent Client Protocol. If the calling agent holds the conversation and may build, Emery has no long turn of its own to show.

## Pilot

#520 runs the [order-export scenario](order-export/README.md) on an Omnia app Emery manages, through the skill. A maintainer starts at one issue and finds evidence on the pull-request head for three claims:

| Claim | Evidence the reviewer should see |
| --- | --- |
| CSV export is retired. | A caller who previously could export CSV can no longer do so on the old route. |
| JSON export reports the count. | An authorized caller gets the orders and an integer `orderCount` matching the returned list, including zero for an empty list. |
| Export permission still holds. | A denied caller receives no orders. |

Two refusals must hold as well. Replacing proposal A with B before A is approved builds nothing. A build that leaves CSV working gives no verified handoff. Neither may depend on the skill remembering a check.
