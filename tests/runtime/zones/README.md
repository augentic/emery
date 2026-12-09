# Bound data: the postcode-to-zone experiment

The fixture for RFC 0001's second experiment ([#455](https://github.com/augentic/emery/issues/455)): can the reviewer, the builder and the verifier hold the same source data after the source branch moves?

`binding_table_after_branch_move` in [`tests/runtime.rs`](../../runtime.rs) runs it under the real runtime and real Git:

1. A repository source is bound at `path = "delivery"`. Its directive is in `delivery/policy.md`, its rows in `delivery/zones.csv` ([`zones-a.csv`](zones-a.csv)). The scripted source answers one `requirement` anchored at the policy, whose `backing` names `zones.csv` and whose `binding` extra is `true`.
2. `emery specify` stages the requirement. The source branch then moves to [`zones-b.csv`](zones-b.csv), rezoning `EC1A` from `A` to `B`.
3. `emery show amendment` shows the record naming `delivery/zones.csv` at the commit it was read at, its bytes equal to `git show <commit>:delivery/zones.csv`, and `EC1A` in zone `A`.
4. A build whose candidate answers `B` for `EC1A` fails verification on that postcode, and the candidate it names answers `B`.
5. A correct build's candidate answers `A`, holds the reviewed record under `spec/`, and its verification passes.

The target is `crates/test-programs/programs/adapter/postcode_target.rs`. Its build reads the table from the record it is assigned and writes a lookup; its verification reads the table from the same record and executes the candidate's lookup against it. No verdict is scripted.

## Reading a larger table without lending the source

`binding_table_target_copy` adds 3,000 postcode rows and commits the identical file at `delivery/zones.csv` in the target base. There are no new grants. After `specify`, the source branch moves to B. `show amendment` names the original source commit, path and digest, **not** the rows. The test reads that path at the two named revisions with Git and compares the bytes to the digest in the review.

The target reads the file from its build tree and checks its digest against the assignment. A candidate that changes both the lookup and its table to B fails the engine's digest check **before** the verifier can trust the changed table. The correct candidate answers A and passes verification from a clean checkout. If the target base cannot supply the file, `specify` refuses the proposal instead (`binding_table_unavailable`).

`binding_table_target_conversion` exercises the same boundary for a target that stores LF rows but checks them out as the reviewed CRLF rows. A converting target base is refused at `specify`; a candidate that introduces the conversion is refused before verification. `git show` confirms that the rejected commits contain LF.

## Record spelling and limit

Both blocks are written and read by `emery_adapter::bound` alone. The block is the last part of the record, after a blank line; the version in its marker keeps ordinary prose that opens a paragraph with `Bound file:` from being read as one (`binding_record_prose`).

- **Inline:** the record text, a blank line, then ``Bound data (v1): `<path>` at commit `<sha>` of `<url>`, <n> bytes, sha256 `<hex>`:`` and a fenced block. Read exactly `n` bytes, excluding any newline added to close the fence. Local files name their project-relative path and source name; inline inputs identify the source rather than claiming a repository origin.
- **Reference:** ``Bound file (v1): `<path>` in the target tree, <n> bytes, sha256 `<hex>`.`` followed by the source path, full commit and repository. The path is relative to both repository roots, including the configured source subdirectory. Where equal tables stand at several paths, the record names the first the target base holds (`binding_table_equal_paths`). The digest describes the file bytes obtained from a fresh checkout, not a Git object ID.
- **Committed bytes:** the version-control capability reads a commit only through a checkout, which applies the repository's attributes and the host's Git configuration. `binding_table_checkout_conversion` shows that `*.csv text eol=crlf` would turn 33 committed bytes into 37; Emery refuses such a file, and binds one an unrelated `filter=lfs` pattern leaves alone exactly as `git show` reads it. The host's `core.autocrlf`, `core.eol` and global attributes remain outside the guest's view until the capability can read a blob as committed.
- **Limit:** 16,384 bytes inclusive (`BOUND_BYTES`). This is a cap on repeated assignment text, not a measured model limit. `binding_table_range_at_limit` exercises exactly the cap and one byte over. Larger whole repository files are hashed incrementally rather than read into a record.

The runtime uses real Git and scripted model turns. These experiments establish delivery and checking, not how often a first-party adapter will identify a binding claim.
