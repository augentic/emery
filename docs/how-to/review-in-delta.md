# Review a staged amendment in Delta

Use `emery-delta` when you want the result of `emery show amendment` in a Delta thread. **The full amendment (or the recovery message and hint) becomes visible to everyone with access to that thread.** Choose an existing thread with the intended audience. The companion never creates or shares one.

1. Install `emery` and the Delta desktop CLI on the machine holding the checkout. From the Emery source tree, install the separate native companion:

   ```sh
   cargo install --locked --path crates/delta
   ```

2. In Delta, choose an **idle** thread with an active local checkout and authenticated thread access. The Delta CLI must support recording contract 8 (`delta --json thread contract`). An entirely local, unpublished thread cannot accept the recording. The companion will not upload it for you.

3. From the checkout where the proposal was staged, run:

   ```sh
   emery-delta show amendment --thread "$THREAD"
   ```

   `THREAD` is the thread ID or share link. If the thread has more than one checkout, pass `--checkout /path/to/the/checkout` explicitly. The directory must be an active checkout root reported by Delta for that thread, not another clone of the same repository. Staged Emery state is local to that checkout.

4. Read the review in Delta. It is one history message, not a live turn: the companion never starts, stops or takes over a turn. Its text is the `body` from `emery show amendment --format json`. For a refusal, the thread shows Emery's error code, message and hint; the companion returns Emery's exit code after delivery. For example, `nothing-staged` (exit 2) does not run `specify`.

The companion stops preparing the review if it observes another turn start or the worktree disappear. It checks that Delta still associates the worktree reference with the same active checkout before reading and again before sending. These checks are not a reservation: thread state can change while Delta processes the append. Even then, the message cannot take ownership of another participant's turn.

## Interrupted delivery

```sh
emery-delta resume --thread "$THREAD"
```

Resume on the same machine and user account. It sends only the saved message: it never invokes Emery. After a lost acknowledgment, it checks the destination again and resends the same bytes with the same producer and sequence number; Delta treats an already recorded message as a duplicate. An unavailable checkout inventory pauses delivery. If Delta reports that the checkout is gone or belongs to a different worktree, the saved review is discarded rather than resent.

If the complete JSONL record would exceed 16 MiB, nothing is queued or sent; read the amendment locally. A definitive Delta refusal is reported and releases the pending slot. Neither case requires `resume`. An interruption before a review was saved leaves no result to deliver; invoke `show` explicitly to request a new read.

Pending records, which can contain the amendment text, live under `$XDG_STATE_HOME/emery-delta` (default `~/.local/state/emery-delta`), outside the repository by default. Keep this directory private and do not put it in a shared checkout. Each explicit review has its own producer identity. A local lock prevents two companion processes from delivering the same pending review concurrently. After confirmation, the pending record is removed.

Pending files from the earlier live-turn prototype do not identify the source checkout and cannot be replayed safely. If the companion reports an unreadable pending review, inspect the thread for an already recorded result, then move the named file to a private backup before requesting a new review.

## Check the integration

Use a disposable thread with two local checkouts of the same repository. Stage a proposal in one and leave the other without one. Save the current checkout and result refs, then:

1. Run `emery show amendment --format json` in each checkout to get the expected body or refusal.
2. Run the companion without `--checkout`: it should ask you to select one, with no new thread message. Repeat with each checkout explicitly. Each result should appear once and match the direct command for that checkout.
3. Run `resume`, then reopen the thread. Neither should produce another review, and the refs and staged proposals should be unchanged.

A thread's messages and watch snapshots are never interpreted as commands. This is a terminal companion, not a Delta composer slash command, ACP agent or model backend.
