# RFC 0002: Make Emery a coding agent for Omnia apps

**Status: proposal. Nothing here is built.** [Where it stands](#where-it-stands) records what has changed beneath it and what comes next. Emery becomes an [Agent Client Protocol](https://agentclientprotocol.com) (ACP) coding agent. An editor starts `emery acp` and hosts it in a thread of its own, as it hosts any other agent. It is **an agent for one job**: changing an Omnia app and its specification together, by [RFC 0001](0001-amendment-first-builds.md)'s rules. It is not a general-purpose coding agent. It gains no chat loop, no tool set and no context management. The command line stays: the agent and the CLI are two transports over one engine.

The dedicated agent assumes RFC 0001's two commands ([#425](https://github.com/augentic/emery/issues/425)), which are now on `main`. Zed is its first client. [Using Emery from Delta](#using-emery-from-delta) need not depend on that agent: the choice is who receives the operator's turn first.

## What kind of agent

| A general coding agent | Emery |
| --- | --- |
| Takes any request. | Takes an intent: what the app should do differently. |
| Edits the working tree as it goes. | Proposes the next specification and design, then builds code, tests and both documents into one commit. |
| Decides for itself when it is finished. | Finishes when verification of that exact commit passes. |
| Keeps its state in the conversation. | Keeps its state in staging and Git. A thread can be closed and nothing is lost. |
| Knows many stacks loosely. | Builds through one target adapter. For an Omnia app that is the first-party `omnia` adapter. |

It declines the rest: answering general questions, making ad-hoc edits, running commands for the operator, and using tools the editor offers.

## Using Emery from Delta

Delta can supply thread context to Emery and show its results without speaking ACP on either side. That is different from placing Emery between Delta's composer and Delta's own agent so it can intercept a command. In Delta 0.31.2, [the ACP client supports Claude Agent, not custom agent commands](https://delta.dev/docs/agents/claude-agent#limitations). The Delta CLI can message a thread's agent, but exposes no documented ACP endpoint for that agent. A `Delta → Emery → Delta` ACP route is therefore not a deployment option for this version.

| Who receives the turn? | How an Emery command runs | When to choose it |
| --- | --- | --- |
| **Emery, through a Delta CLI plugin** | An operator would invoke a proposed native companion, `emery-delta`, to check the thread and its checkouts, run the local `emery show amendment` and record the result in the thread. | The checkout is local and the operator wants a shared record. No ACP host is required. A handoff to a Delta agent is separate work. |
| **Delta's agent, with skills or MCP tools** | A [skill](https://delta.dev/docs/agents/skills) tells the agent how to invoke the local CLI. An [MCP server](https://delta.dev/docs/agents/mcp) could instead offer typed operations such as `emery_show_amendment` and `emery_build`. | The operator wants to ask for Emery work in an ordinary Delta conversation. The agent chooses or follows the tool call; neither mechanism intercepts the prompt. Delta supports remote HTTPS MCP servers, not local stdio servers. A service must identify the repository and revision and have access to the corresponding Emery state; it does not inherit the thread's checkout. |
| **An ACP router, before a general agent** | In a client that can launch a custom ACP agent, a wrapper handles `/emery …` in code and forwards other prompts to a downstream ACP agent. | The command must run without a model interpreting it, and ordinary conversation must still work in the same session. This is not the dedicated `emery acp` mode below, where plain text is an Emery intent. |

**First Delta experiment: the CLI plugin.** With an amendment already staged, invoke the companion for `show amendment` in the selected project checkout. Have it run `emery show amendment --format json` and record the target's amendment or recovery error using the [CLI output contract](../docs/reference/cli-output-shapes.md). This proves checkout selection and result delivery with today's CLI, without starting a build or waiting for RFC 0001. The companion belongs outside the engine guest: it needs to run the two CLIs, not extract evidence or implement build tasks as a Wasm adapter.

The [Delta plugin contract](https://delta.dev/docs/cli/build-a-plugin) separates observing, recording and asking an agent to act. `delta thread watch` supplies context; `delta thread append` records activity but does not execute it. If a workflow needs a Delta agent's answer, explicitly hand the question to a separate worker thread with `delta thread send --from <emery-thread> <worker-thread>`. Reconnecting a watch must not re-run a command from its snapshot. Check that reconnecting after the experiment neither invokes Emery again nor duplicates its recorded result.

If interception is the requirement, test the router instead: `/emery show amendment` must reach Emery exactly once and never reach the downstream agent; an ordinary question and its permission requests and cancellation must pass through without Emery treating the question as an intent. One wrapper suffices for that experiment. The [ACP conductor](https://agentclientprotocol.github.io/rust-sdk/conductor.html) is an option if multiple independent proxies later need to compose. Neither routing commands nor recording their results replaces the model worker inside `specify` or `build`.

## The operator's thread

For the dedicated agent, one entry in the editor's settings registers Emery. In Zed:

```json
{
  "agent_servers": {
    "Emery": { "type": "custom", "command": "emery", "args": ["acp"] }
  }
}
```

In a configured project, the operator opens an Emery thread and types what should change:

> Retire CSV order export. Keep JSON export and its authorization.

1. **Propose.** The agent runs `specify` with that text as the intent. It replies with the target, the base commit, the short diff, and whether anything is ready to build.
2. **Ask.** If something is ready, the editor shows a permission prompt: **Build** or **Not now**.
3. **Build.** On **Build**, the agent runs `build` and shows its stages as a checklist. It ends with the repository, the result ref, the base and result commits, the verification outcomes and the files that changed. It says the checkout did not move.

```mermaid
sequenceDiagram
    participant O as Operator
    participant Z as Editor
    participant E as Emery

    O->>Z: types an intent
    Z->>E: session/prompt
    Note over E: specify
    E->>Z: agent message with the short diff
    E->>Z: session/request_permission
    Z->>O: Build or Not now
    O-->>Z: Build
    Z-->>E: allowed
    Note over E: build and verify
    E->>Z: checklist and tool call updates
    E-->>Z: turn ends
```

Three slash commands cover the rest: `/build` builds the staged proposal, and `/show spec`, `/show design` and `/show amendment` print the documents `emery show` prints. Text that does not start with a command is an intent. A new intent replaces a proposal that has not been built, and the reply says so.

## How the thread maps to the engine

| ACP | Emery |
| --- | --- |
| `initialize` | Protocol version 1. Prompts carry text and resource links, the baseline every agent must accept. No session loading and no authentication methods. |
| `session/new` with `cwd` | The project the session works on. It must be the directory the agent was started in (see the limits below). MCP servers the editor offers are ignored. |
| `session/prompt`, plain text | `specify` with the text as its intent, then the permission request when something is ready to build. |
| `session/prompt`, `/build` | `build`, with no prompt. Typing the command is the consent, as it is in a terminal. |
| `session/prompt`, `/show <document>` | `show`. The Markdown projection is the reply. |
| `session/request_permission` | **Build** (`allow_once`) or **Not now** (`reject_once`), over a pending tool call that names the proposal. |
| `session/update`: `plan` | The build's stages as a checklist. |
| `session/update`: `tool_call`, `tool_call_update` | The build itself: pending while the prompt is open, in progress while it runs, then completed with the result or failed with the verification outcomes. |
| `session/cancel` | Drops the running operation. The turn ends `cancelled`. |

A refusal with a recovery code is an ordinary outcome, not a protocol error. The agent replies with the code, the message and the hint, and the turn ends normally. A JSON-RPC error is kept for a broken request.

## The prompt is not approval state

RFC 0001 cut `apply` and any stored approval: `specify` proposes, `build` implements. The prompt keeps that. **Nothing is stored.** The answer decides one thing: whether this turn goes on to build.

- **Not now** leaves the proposal staged, exactly as `emery specify` leaves it. `/build` builds it later, and a new intent replaces it ([#454](https://github.com/augentic/emery/issues/454)).
- `emery build` in a terminal never asks. The engine does not change.
- There is no "always build" option in the first version.

## One binary, one engine, two transports

`acp` is a verb of the one binary, served by the engine guest. It is a loop that reads JSON-RPC from stdin and writes it to stdout, and it calls the same `specify`, `build` and `show` operations the CLI verbs call. It lives in a new crate beside `crates/cli`.

- **No second contract.** The agent reads the engine's typed outputs and errors. It does not parse the CLI's envelopes.
- **No change to what a run can reach.** The mount, the grants, the adapter store, the storage and the model backend are the ones `src/main.rs` compiles in today. Model credentials come from the environment the editor passes, never from a project file. A missing key is reported on the first intent.
- **No Omnia change expected.** `export!` accepts a plain async entry beside the buffered router, the host passes stdin through and writes stdout as it arrives, and WASI 0.3 exposes both as streams. This is from reading Omnia 0.38.1, not from running it. Emery now builds on Omnia 0.39, and the reading has not been repeated there.

Three limits follow from running in the guest:

- **One project per process.** A run's one mount is the directory the binary was started in. Zed starts an agent in the project's first root and names a directory for each session. A session for any other directory, such as a second root or a thread in another Git worktree, is refused with a message that says why.
- **The loop must listen while a run is in flight.** A cancel or a permission answer arrives on stdin during a build. The engine already runs concurrent work in the guest, but reading stdin beside it is unproven. It is the first experiment.
- **A trap ends the agent, not one command.** The rule that production code never panics now protects a whole thread.

## Progress is an engine contract

Today a run reports progress as tracing and its result at the end. The engine instead reports each stage to its caller as it starts and ends: resolving the target, reading sources, staging the proposal, checking the base, implementing, committing the candidate, each verification check with its outcome, and advancing the result ref.

The transport decides what to do with a stage. The CLI logs it, as it logs `info` lines today. The agent sends it as the checklist and as tool call updates. Both run in the same process as the engine, so nothing has to be carried between processes.

One thing stays invisible: what the model worker does inside an implement or verify turn. The model interface returns only the answer. Showing the worker's reads, edits and commands in the thread, for which ACP has subagent sessions, needs a change to that interface in Omnia.

## Decisions needed

1. **How does the built code reach the checkout?** An operator expects a coding agent to leave code where they are looking. RFC 0001 leaves the result on a ref and never moves the checkout.
   - **Show it.** The thread shows the changed files as diffs between the base and result commits, and the commands that take the result. The operator takes it.
   - **Offer it.** After a verified build, a second prompt offers to fast-forward the checkout to the result. It is refused when the tree is dirty or the move is not a fast-forward.
   - Recommendation: show it first. That changes no invariant and tells us whether the gap matters in practice. Offering it is a new operation that writes the checkout, and deserves its own RFC.
2. **What does the first thread in an Omnia project need?** Today a project names its target adapter by exact reference in `emery.toml`, and nothing defaults.
   - **Require the file.** With none, the thread replies with the hint and stops.
   - **Offer to write it.** Behind a prompt, the agent writes an `emery.toml` naming the first-party `omnia` and `intent` adapters at versions this binary knows.
   - Recommendation: require the file first. Offering to write it is what makes Emery feel like an agent *for Omnia*, but it puts adapter versions in the binary and adds a write to the project. Decide it once the thread works.

## Later

- **Asking instead of refusing.** When sources conflict or required information is missing, RFC 0001 refuses the proposal and reports the competing statements. A thread could ask the operator which one stands, with ACP's elicitation, and run again with the answer as an intent under the same authority rules. This is the interaction that most separates Emery from a general agent, so it should be designed on purpose.
- **Showing the worker**, as above.
- **Session settings and history.** The model as a session option, a review-before-build switch, and listing or loading earlier threads.
- **Mentioned files as sources.** A file the operator mentions is not yet a source for the run.
- **The ACP registry, proxy chains and protocol version 2.** The registry is curated and requires an authentication method. Proxy chains are unstable. Version 2 is in preview; Zed tries it behind a flag and falls back to version 1.
- **Another model backend.** Emery keeps the Cursor backend. Driving other agents as the worker, over ACP, is separate work in Omnia.

The agent plugin's `specify` and `build` skills (`plugins/emery/`) and the Augentic skill pack ([#431](https://github.com/augentic/emery/issues/431)) are unaffected. They serve the editor's own agent; this is an agent of Emery's own.

## Rollout and evidence

The dedicated ACP agent lands after [#425](https://github.com/augentic/emery/issues/425), which has landed. Its checks are independent of the Delta CLI plugin experiment above.

1. **Can the guest hold the conversation?** Build the smallest `emery acp`: it answers `initialize` and `session/new`, runs `/show spec`, and ends a slow turn `cancelled` when the cancel arrives mid-run. If reading stdin beside a running operation does not work in the guest, stop: the verb then needs a host-side hook in Omnia, and this section is rewritten.
2. **Does the engine report its stages?** Add the stage records and have the CLI log them. Its output and exit codes do not change.
3. **Does the thread run the order-export journey?** Drive `emery acp` over stdio with a scripted client against the [order-export fixture](order-export/README.md). The proposal summary matches the CLI's. **Not now** builds nothing and leaves the proposal staged. **Build** produces the same verified result as `emery build`. `/build` after **Not now** builds it. A second intent replaces the first. A cancel during the build leaves the result ref where it was.
4. **Does a real editor agree?** Run the experimental [ACP test kit](https://github.com/agentclientprotocol/acp-tck), then the same journey by hand in Zed with its ACP log open.

## Where it stands

Checked at `main` `12eac987`. None of the four checks above has been run. There is no `acp` verb, no stage record in the engine, no `emery-delta` companion, no MCP server and no router.

### What has changed beneath it

- **The two commands exist.** `specify` and `build` are on `main`, unreleased. A passing build sets the target's local result branch, `emery/<target>`, to the verified commit. That branch is the "result ref" a thread reports.
- **One Delta route exists in its skill form.** The agent plugin's `specify` and `build` skills tell an editor's own agent how to run the local CLI. That is the second row of [Using Emery from Delta](#using-emery-from-delta), by skill, not by MCP.
- **A third operation has one engine entry.** `emery roadmap` ([RFC 0003](0003-github-roadmap.md)) shipped on the CLI because Omnia 0.39 stays in command mode. Its engine operation, `roadmap::review`, is the one another client would call. The thread's commands above do not reach it.
- **Omnia moved to 0.39.** The claim that the guest can serve the loop was read at 0.38.1.
- **The Delta limits are dated.** They were read at Delta 0.31.2 and have not been rechecked.
- **The protocol version is settled.** It is version 1, as this RFC has it, and RFC 0004's editor experiment uses the same.

### Next actions

- Read Omnia 0.39 for the plain async entry and the stdin and stdout streams, then run the first check. It is still the one that can stop this design.
- Add the stage records to the engine. The CLI logging them needs no agent, and [RFC 0004](0004-reviewed-omnia-changes.md)'s clients need the same progress.
- Decide whether the thread reaches roadmap review, and under which command.
- Settle the two [decisions needed](#decisions-needed) once a thread runs. Neither has been decided.
