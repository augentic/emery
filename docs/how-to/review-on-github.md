# Keep change requests in GitHub Issues

This guide sets up a project so `emery change` keeps each [change request](../glossary.md#change-request) in one GitHub issue, where the team can read and discuss it before review, and `emery build` completes it there. It is for operators who already author changes with the local store.

## Contents

- [Before you start](#before-you-start)
- [Select the GitHub store](#select-the-github-store)
- [What the choice of store changes](#what-the-choice-of-store-changes)
- [Confirm where Emery writes](#confirm-where-emery-writes)
- [Open, refine and discuss a change](#open-refine-and-discuss-a-change)
- [Build and complete a change](#build-and-complete-a-change)
- [When an edit competes or a reply is lost](#when-an-edit-competes-or-a-reply-is-lost)
- [Limits](#limits)
- [Not settled yet](#not-settled-yet)

---

> [!NOTE]
> The shipped `emery` reads and lists requests in GitHub Issues but does not write them yet, a build's completion included: writing waits until a token with only Issues read access is shown to read an issue's edit history. Until then, a run that would write, or a build of a change kept there, refuses with `bad_request`. This guide describes the store as it behaves where writing is enabled.

## Before you start

You need:

- a GitHub repository for the requests, such as `acme/orders-changes`. Emery needs no Projects board and no issue type there;
- a token that can read the repository's issues and their edit history, in `GITHUB_TOKEN` where you run `emery`: a classic token with the `repo` scope. Reading and listing read each issue's edit history, as writing does. The runtime reads the token itself; no adapter or guest sees it, and `emery.toml` cannot hold it.

Emery never adopts an issue it did not write. Other issues in the repository, including any an earlier roadmap publisher left, are ignored.

## Select the GitHub store

Add a `[change]` table to the project's `emery.toml`:

```toml
[change]
store = "github"
repository = "acme/orders-changes"
```

`emery change`, `emery show change` and `emery build` read the same table. A change file passed with `--config` that has no `[change]` table uses the project's, as it uses the project's `[target]`, so changes authored from a separate file of sources land in GitHub too. A change file with its own `[change]` table uses that table instead; `store = "local"` keeps its changes on the author's machine. A store that cannot open fails the run; Emery never falls back to the local store. See [the `[change]` table](../reference/config.md#the-change-table).

## What the choice of store changes

The store keeps a change request; it never decides what the request resolves to. Both stores hand back the typed request exactly as it was saved, under the same digest, so for the same target and base commit:

- `emery show change` reviews the same records and prints the same [proposal](../glossary.md#proposal) ID, whichever store holds the change;
- `emery build` builds the same proposal and holds the build to the same records;
- regrouping a change's work items moves its digest in either store and leaves its proposal ID standing.

What differs is where the request lives and how it is written:

| | Local store | GitHub store |
| --- | --- | --- |
| Change number | Counted by the store, from 1 | The issue's number |
| Summary outside Emery | None | A readable issue summary; Emery reads only the typed request |
| Confirmation | None | `--confirm` before any write |
| Size limit | 8 MiB of compact JSON | 65,536 characters of issue body, [below](#limits) |

A build's receipt names the store and the change number (`Emery-Store`, `Emery-Change`), so the commit records which store's change it completed. A change that fits the local store but not one issue is refused by the GitHub store with both sizes; it is never shortened.

## Confirm where Emery writes

Reading and listing need no confirmation. The first run that writes stops before any source runs:

```console
$ emery change -d intent="Count the orders a JSON export returns."
error[destination-unconfirmed]: the `github` change store writes to `acme/orders-changes`, a private repository, which this run has not confirmed. Once you have checked who can see it, re-run with `--confirm acme/orders-changes:private:R_kgDOexample`
  hint: check who can see the repository the message names, then re-run with the `--confirm` value it gives; a renamed or replaced repository, or one whose visibility changed, asks again
```

Check who can see the repository, then run again with that value:

```console
$ emery change -d intent="Count the orders a JSON export returns." --confirm acme/orders-changes:private:R_kgDOexample
```

The value names the repository, its visibility and GitHub's stable ID for it. If the repository is renamed, replaced, or made visible to more people, the old value no longer matches and Emery asks again (`destination-unconfirmed`). Confirming where to write never approves a build.

## Open, refine and discuss a change

Each change is one issue, and the issue's number is the change's number:

```bash
emery change -d intent="…" --confirm <destination>      # opens an issue, say #42
emery change 42 -d intent="…" --confirm <destination>   # refines it
emery change --list                                       # open changes, no confirmation
emery show change 42                                      # review it
emery change 42 --abandon --confirm <destination>         # closes the issue
```

The issue holds a readable summary: the intent and notes, the work items, and each record the change adds, changes or retires. A work item shows its ID, its title unless that only repeats the intent, and the records it names. A record shows its ID and one label: a requirement's subject, a decision's title or a contract's name. Read the records whole with `emery show change <number>`. After it, an HTML comment GitHub does not render holds the typed request. Emery reads only the typed request back. Comments, and edits to the summary, are discussion: they never change the request. Refine the change with `emery change <number>`.

Abandoning a change closes its issue. Emery lists only changes whose issues are open, so reopen an issue someone closed by hand to see its change listed again.

An issue's edit history keeps every body it held, so a credential written there cannot be taken back. Before `emery change` opens or refines a change, it holds the whole request it would write to the [secret gate](../explanation/security-and-sandbox.md#before-a-change-request-is-saved). A request that carries a credential is refused (`secret-detected`) and no issue is written: remove the credential from the sources and run again.

## Build and complete a change

Review the change with `emery show change <number>`, then run the build command it prints with the same `--confirm` value:

```bash
emery build --change 42 --proposal <id> --confirm <destination>
```

The proposal ID approves the build; the confirmation only lets Emery write to the issue. Once the verified commit is on the local result branch, Emery completes the change in one write to its issue: the typed request records the proposal and the commit, the summary shows them, and the issue closes. Nothing is pushed.

The typed request decides the change's state, not whether its issue is open. Closing an issue by hand neither completes nor withdraws its change; it moves the change's version, so a build that read the earlier version stops (`change-moved`) and the next run completes the change at the new one, leaving the issue closed.

If a build published its commit but could not complete the change, because GitHub refused it, the reply was lost, or someone edited the change, the error names the published commit. Run the same `emery build` again. It proves the delivery from Git, builds nothing and leaves the result branch where it is:

- a change still open at the version built is completed, once;
- a change whose lost completion landed reports `already-published` and writes nothing;
- a change edited or regrouped since its build stays open (`change-moved`); review and build it again.

A completion that lands over someone's edit, close or abandonment in the instant after Emery's last read is named, as below (`change-overwritten`), and the message says the change was completed: open a new change for anything the replaced version held. The same code for an earlier write, which Emery settles before completing, says the change was not completed: run the same build again. If Emery cannot read the change back to tell which happened, the message says whether it was completed is unknown: read it with `emery change <number>`, then run the same build again, which completes it only if it is still open and otherwise reports `already-published`.

## When an edit competes or a reply is lost

GitHub cannot refuse an issue edit that lands over another, so Emery finds one rather than prevents it:

1. Just before writing, it reads the issue again. A change that moved since the run read it is refused, writing nothing (`change-moved`).
2. It records the write in a journal under `.emery/storage/`, then sends it.
3. It reads the issue's edit history and timeline. If another edit, close, reopen or rename came between the version it read and its write, the run fails with `change-overwritten`, naming who did what and when, and whether the history still holds what the write replaced. Compare the two versions in the issue's edit history, then refine the change to carry over anything the replaced version held.

If the reply is lost, or the history cannot show the outcome, the run fails with `change-uncertain` and keeps the write in its journal. Read the change with `emery change <number>`, or list them with `emery change --list`, before writing again. Emery settles the journal before writing again:

- a new change that landed is the change a retry of the same request answers, found by the body its issue was created with, even after a teammate refined it; Emery never creates it twice, and a write to another change leaves it for that retry;
- an edit that landed over another is reported, as `change-overwritten`;
- a write the history still cannot show is reported once more, and that run writes nothing. A later run writes from a fresh read.

A write is judged by its result, whoever saved it: it is safe when exactly one edit holds the body Emery sent and that edit directly follows the version it read. Emery and someone using the same token are the same login to GitHub, so authorship cannot decide it.

## Limits

These hold on GitHub as observed on 2026-12-20; GitHub does not document them as guarantees:

| Limit | Behaviour |
| --- | --- |
| Issue body | At most 65,536 Unicode characters, on a create and on an edit alike. Emery counts the whole body, summary included, before writing, and refuses a longer one as `too-large` in characters. An open change is counted as it would stand completed by the longest proposal, commit and issue number, 414 characters longer for a new one, so every change it accepts can still be completed or abandoned. It never truncates. |
| Conditional writes | None for issues. Emery detects a competing edit afterwards, as above. |
| Quick edits by one login | Several edits within one second each keep their own history entry, so Emery names a version by the edit's ID, never its time. |
| Edit history | Each entry holds that version's full body, unless someone deleted its text. |

### How large a change fits

The typed request takes most of an issue body: every record whole, each citation and each work item. The summary adds about 60 characters for each record. A contract counts its whole definition, each `<` and `>` as six characters.

A new target's first change, adding its whole specification, is usually the largest. Emery's test `first_change_fits` builds one of 36 requirements with three scenarios each and 8 decisions, its text as long as the specification fixtures in Emery's own repository. Its body is 55,392 characters, and 55,806 counted as it would stand completed, leaving 9,730 to spare. Each further requirement of that shape takes about 1,350 characters. The same change with every text 30% longer does not fit.

A change that does not fit is refused with `bad_request`, giving its size and the maximum in characters, and no issue is created or edited. Either:

- author part of it: run `emery change` with fewer sources, build that change, then add the rest in another change;
- or keep it in the local store, whose limit is 8 MiB: a [change file with its own `[change]` table](#select-the-github-store) and `store = "local"` keeps its changes on your machine.

## Not settled yet

- **Fine-grained tokens.** Whether a fine-grained token with Issues read-only access can read the edit history is `[unknown]`. Reads need it too, so use a classic token with the `repo` scope until it is settled. The shipped `emery` does not write to GitHub until then.
- **Larger changes.** A change that outgrows one issue cannot yet be split across a parent and its sub-issues.
