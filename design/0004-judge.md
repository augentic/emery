# RFC 0004: Build and amend Omnia services with a small language model

**An idea on the whiteboard, not a delivery plan.** Decisions and the roadmap belong in issues.

Every client engagement targets Omnia. Nearly all involve HTTP services; about half involve messaging. Can we deliver changes to those services using less energy than our usual workflow, without sacrificing behaviour or spending more time repairing them? For clients who require data sovereignty, can we do the whole job on premises?

The hypothesis is that **the Omnia target adapter can make the implementation task small before a model sees it**. Rust supplies what the reviewed contract determines. A small language model implements the client-specific rule that remains. The client gets ordinary Omnia code, the specification and design beside it, and examples the next engineer can run without the original agent session.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="0004-judge-dark.svg">
  <img src="0004-judge.svg" alt="Proposed workflow: the CLI or an ACP editor calls the same engine. The Omnia adapter builds the approved proposal, using a small model only for remaining logic. Checks on the exact candidate decide the handoff.">
</picture>

## From client intent to a candidate

1. **Agree on the behaviour.** A skill helps the engineer ask what changes, what must still hold, and which example would tell the difference. Source adapters supply evidence; `emery specify` proposes the requirements and design decisions. An ambiguity goes back to the client or engineer, not to a model to settle.
2. **Approve one proposal.** Review the amendment with `emery show amendment`. Today [`emery build`](../docs/reference/cli/build.md) builds what is staged. Approval should name the target, proposal ID and base commit. If B replaces A while the maintainer reviews A, or the base moves, Emery must refuse that approval before loading the target adapter ([#522](https://github.com/augentic/emery/issues/522)). That rule belongs in Rust, not in a skill.
3. **Build through the adapter.** The [Omnia adapter](https://github.com/augentic/emery-adapters/blob/8ca2d86196be4df31005b1345215762a373da987/adapters/omnia/src/lib.rs#L60-L72) already lays out Rust code before its model turn. Use macros and templates for route or topic registration, handler signatures and test scaffolding. Give the model the remaining business rule, the relevant SDK signatures and the agreed examples. If nothing remains, skip the model turn. If bounded repairs fail, hand the work to an engineer.
4. **Judge the commit, not the author.** Emery commits the code and proposed pair together, verifies a clean copy and advances only the local result branch on a pass. Today it [decides from checks the adapter reports](../docs/explanation/builds.md#who-decides-the-verdict). In the pilot, run the agreed examples against that commit independently of whoever wrote the patch. The builder cannot rewrite the expected results, including for behaviour that must not change ([#526](https://github.com/augentic/emery/issues/526)). Return check results even on failure ([#523](https://github.com/augentic/emery/issues/523)). A missing, skipped or failed required check gives no verified handoff. A maintainer decides whether to submit or merge; a different PR head needs fresh evidence ([#513](https://github.com/augentic/emery/issues/513)).

## Two ways to call one engine

The **CLI** must be sufficient: an engineer can run the proposed workflow from a terminal without a coding-agent session or credential. A host agent using a skill, a script or CI can call the same commands. The proposal lives in project storage and the result in Git. Issue tracking and PRs stay in the team's existing workflow.

For direct review, try Emery as the **agent** in the [Agent Client Protocol (ACP)](https://agentclientprotocol.com), with the editor as its client. This interface does not exist today. Once an amendment works via the CLI, try it in one editor the team uses: inspect it, approve or decline, and see which checks ran on which commit. Replace A with B while approval is open; expect the same refusal as at the CLI. Close the session and inspect the proposal or result from the terminal. Keep ACP if it helps review without another model relaying commands or the editor duplicating an engine rule. The builder does not depend on it.

## Pilot

Build **and then amend** two services on hardware the team would actually use. Agree on the examples before either builder starts. First try the HTTP workflow from a clean terminal with a pinned model the team already uses. That run tests the recipe, not the small model. Then compare the team's usual engineer and host agent, using their normal Omnia templates, against the adapter with a pinned, already-trained small model. Use the same base, reviewed proposal and independent checks for both.

| Work | First build | Amendment and evidence |
| --- | --- | --- |
| HTTP service | Build the [order-export example](order-export/README.md) on Omnia: authorized callers can export CSV or JSON. The existing fixture is Node. | Retire CSV and add an integer `orderCount` to JSON. An authorized caller can no longer export CSV. Counts match both two returned orders and an empty list; a denied caller still receives no orders. A candidate that leaves CSV working must fail. |
| Message consumer | Record each placed order once, even when the same event is delivered twice. | Publish an acceptance message when an order is first recorded. Deliver the same event twice through the host; observe one stored order and one outbound message naming it. A registered consumer that produces no message must fail. |

**Environmental cost comes first.** Report attempts, acceptances and watt-hours per accepted change. Meter specification, build and verification, counting failed attempts, repairs and fallbacks. Name the hardware, model and what the meter covered. If the usual host's inference energy is `[unknown]`, report that gap rather than claim a saving from tokens or price. Record engineer time and distinguish a human repair from a small-model success. Account for disclosed pretraining costs separately. Consider fine-tuning only if a recurring failure warrants it and the energy saved at actual delivery volume could repay data generation and training.

**Test sovereignty end to end.** The shipped binary uses Cursor; the [`genai` development build](../docs/reference/deployment-profiles.md#local-model-development-binary-emery-dev---features-genai) can use a local endpoint. With dependencies available locally and external access blocked, specify, build and verify without client material, prompts or traces leaving the premises. No cloud fallback. A local build after remote specification does not pass.

Repeat on a second engagement with another engineer before expanding. If the specialist cannot save energy at the same behavioural standard and a workable review cost, keep the Rust scaffolds and examples rather than build a more general agent.

Track the terminal workflow in [the reviewed-change goal](https://github.com/augentic/emery/issues/520) and the energy and on-prem trials in [the small-model goal](https://github.com/augentic/emery/issues/432). The separate [host-builder experiment](https://github.com/augentic/emery/issues/528) is a comparison, not a prerequisite for either.
