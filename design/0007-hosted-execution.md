# RFC 0007: Hosted execution

**An idea on the whiteboard, not a released mode.** It builds on [RFC 0005: Change-driven delivery](archive/0005-change-driven-delivery.md) and [RFC 0006: The system specification](archive/0006-system-specification.md), which are built and archived. The examples assume both.

**Borrow the agent host's access to models. Keep Emery in charge of the work.**

An engineer already signed in to a coding agent should be able to author a change without configuring another model provider for Emery. A colleague should be able to review that change from a terminal and build it without the agent, the conversation or the original model.

Standalone execution remains the default and the reference for evaluating hosted execution. We can test [Emery's delivery model](0004-directed-delivery.md#what-a-working-delivery-model-looks-like) without an agent host.

Today the [agent plugin](../plugins/emery/README.md) runs the same executable and relays its output. In hosted execution the plugin also connects the running executable to the agent host for [model turns](../docs/glossary.md#turn-and-brief). Choosing where a turn runs changes neither what counts as evidence nor what the operator approves.

![The engine and adapters ask questions through omnia:model. Standalone execution uses Emery's model connection. Hosted execution uses the agent host's connection. Git and the stores stay with Emery in both modes.](0007-hosted-execution.svg)

## Start in chat, finish in a terminal

Suppose the team has discussed daily exports, but the operator asks for just one change:

> Show how many orders the JSON export returned, including zero.

1. The plugin submits that sentence as an explicit `intent` source to `emery change`. The discussion about scheduling stays in the conversation.
2. The source adapter asks for evidence. The host supplies a model to answer that question. Emery checks the answer and reconciles the claim with [the existing JSON export, `REQ-002`](archive/0005-change-driven-delivery.md#why-the-count-belongs-to-req-002).
3. Emery asks for scenarios. The model can describe the count for an empty export. It cannot prescribe an `orderCount` field on the client's behalf. An exact response shape needs its own authority.
4. Emery saves the named change in the team's change store. The operator can close the chat.

With access to the same store and target, a reviewer runs `emery show change <id>`. Resolution needs no model. Given the same change and base, the reviewer must see the same proposal ID in either mode. The builder passes the change number and approved proposal ID to `emery build`. A different base or proposal still [requires fresh review](archive/0005-change-driven-delivery.md#one-review-one-delivery).

Neither a chat transcript nor a hosted session is part of the [system specification](archive/0006-system-specification.md#what-belongs-in-git). Two models may draft different changes. They cannot resolve the same saved facts differently.

## Replace one backend

The [runtime](../src/main.rs#L113-L129) connects `WasiModel` and `WasiVcs` separately. Add a hosted implementation of Omnia's `ModelClient` alongside Cursor and GenAI. Keep Git, storage and the change store independent of that choice. Both [engine briefs](../crates/engine/src/brief.rs#L49-L90) and [adapter questions](../crates/sdk/src/extract.rs#L702-L745) already use `omnia:model`. Neither should branch on the agent host or require a new adapter contract.

| Responsibility | Owner in hosted execution |
| --- | --- |
| Model selection, sign-in, consent and quota | Agent host |
| Instructions, evidence, answer schema and available tools | Engine or adapter asking the question |
| Tool dispatch, limits and delivery of answers for checking | Hosted backend through Omnia's `ToolHost` |
| Findings, reconciliation, approval checks, verdict and publication | The same adapter and engine rules as standalone execution |

Select hosted execution explicitly for one invocation. Before sending source material, establish which host will receive it and whether it can meet the turn's restrictions. Never copy provider credentials into Emery or silently switch providers if the host refuses, disconnects or exhausts its quota.

## Two ways to answer the same question

**Try delegated turns first.** A host that can call tools need not expose an inference API. Let the plugin start a live Emery process and collect its pending questions through ordinary tools, for example over the Model Context Protocol (MCP). The start call must return control to the agent rather than wait for an answer only that agent can supply.

![The plugin starts a session, collects a question and delegates it to an isolated worker. The worker reads an offered reference through Emery, submits an answer and corrects it after Emery reports missing evidence. Once Emery accepts the answer, the plugin asks for the next question or the result.](0007-delegated-turn.svg)

Keep the guest and its checks alive while the backend waits. Several extraction turns can be outstanding. Bind each tool call and answer to its session, turn and current round. Reject stale or duplicate submissions without repeating an edit. Corrections stay within the turn's budget. Cancellation, timeout or loss of the session ends outstanding work. Never save a partial draft or overwrite a prior change with one. Starting again need not restore a suspended guest.

**Prefer direct inference where available.** A host extension could instead submit the same bounded request to the host's model API and return tool calls and answers to Emery. This avoids an agent relaying every exchange, but requires an integration for each host. Keep the distinction inside the backend. Neither path needs the host to understand a requirement, a contract or a verdict.

## Where the host's authority ends

The parent conversation can help the operator clarify intent. A worker answering a question gets only that question's context, not the parent's history, memory, repository access or general-purpose tools. A skill asking the agent to ignore those capabilities does not isolate it. If the host cannot restrict a worker, refuse the affected operation.

In particular, do not hand the assignment to the parent agent and ask it to edit the checkout. That would make the [host agent the builder](0004-directed-delivery.md#host-agent-independent-without-building-a-host-agent). The target adapter still lays the scaffold. Route edits through its [guarded build tools](../crates/sdk/src/target.rs#L632-L672). Any shell must run under [Emery's confinement and worker grants](../docs/explanation/security-and-sandbox.md#3-kernel-confinement-for-model-workers), not the parent agent's permissions.

Verification gets a fresh copy of the candidate, no builder conversation and [no write tool](../crates/sdk/src/target.rs#L708-L728). A tracked change invalidates the verdict. Only Emery can advance the local result branch after a pass. A disconnected chat is not evidence that publication failed; use the [delivery receipt](archive/0005-change-driven-delivery.md#if-publication-is-interrupted) before retrying.

## First experiment

Use one host, one inline intent and the order-export example above. Leave hosted builds out. The experiment succeeds if:

- Both an adapter question and an engine brief run through the host without separate model credentials or changes to the source adapter.
- A rejected answer returns findings to the same worker. A corrected answer proceeds. Cancelling instead leaves the last saved version intact.
- The worker cannot see the earlier scheduling discussion or use an unoffered tool. The saved change revises `REQ-002` without adding scheduling or changing permissions.
- After the session ends, standalone review resolves the same saved change against the same base to byte-identical documents and the same proposal ID.

Then try concurrent extraction over repository sources. Consider hosted builds only once a host can demonstrate the required isolation and Emery can run the confined toolchain inside it.

## Open questions

- Which host can start a fresh worker with only the supplied tools, and what can the integration verify before it shares source material?
- How do delegated turns compare with direct inference in elapsed time, context consumed and correction rounds for the same request?
- Can the hosted backend serve other Omnia guests unchanged? Keep Emery's plugin and change workflow out of any shared transport.
