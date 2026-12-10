# 0003 — A session is done only with recorded evidence, labelled verified, reviewed or not run

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** every change session, session result files, capture and benchmark
claims

## Context

Terra's history and current working tree were built by agent sessions whose
measurements live in session result files. That evidence culture exists for a reason:
agent-reported numbers and green test suites are easy to over-claim. A passing
suite does not prove a planet looks right, and a capture taken in a sandbox that
hides Metal proves little about the desktop. “Done” has to mean something a
second person can check.

At the same time, final reports drift toward “all tests pass” with no command,
no counts and no mention of the gate that was skipped. That is unfalsifiable and
hides the exact information the next session needs.

## Decision

A session is complete only when its result file records what was actually run.
For each gate, record the exact command and the outcome:

- **Verified** — executed in this session; quote the exit status and the counts
  or key output line.
- **Reviewed** — read and reasoned about, not executed. Say what was read and
  why that is enough.
- **Not run** — say why (sandbox, no GPU, out of scope) and what that leaves
  unproven.

Rules that follow from this:

1. Standard gates before “done”: `cargo fmt --all --check`,
   `cargo check --locked --workspace`, `cargo test --locked --workspace`,
   `cargo clippy --locked --workspace --all-targets -- -D warnings`. Docs work
   also runs the doc tests and checks relative links.
2. State test counts, and explain any change from the current baseline (see
   [`docs/08-development.md`](../08-development.md#3-verified-baseline-for-this-documentation)).
3. Never record a task as done if a required gate was skipped or failed. Record
   the blocker instead.
4. Record the working-tree base and the files changed, including new files.
5. Separated claims: display frame time, CPU command-recording time and GPU pass
   time are reported separately; a capture or performance number cites a
   reproducible fixture and the exact command.
6. A passing suite is not evidence of visual quality or documentation quality;
   say what was reviewed by eye and what was not.
7. Do not disable, skip or weaken a failing check to reach “done”. Fix it, or
   record it as a known gap and leave the task open.

Evidence goes in the result file beside the active plan. Chat is not the record.

## Rejected alternatives

- **Report only in chat.** Lost at session end, not reviewable with the diff, and
  impossible for the next session to audit.
- **“All checks pass” with no commands or counts.** Unfalsifiable; it hides which
  gate was skipped and makes regressions in the count invisible.
- **Rely on CI as the evidence.** CI runs a subset, and the interesting claims —
  GPU captures, Metal availability, benchmark medians — are local.
- **A simple pass/fail column.** It erases the difference between “ran and passed”
  and “did not run”, which is exactly the distinction that matters.
- **Put evidence in the commit message.** The working tree is uncommitted and
  sessions may not commit at all; commit history is not the handoff.
- **Suppress or `#[ignore]` a flaky test to finish.** It converts a known defect
  into invisible behaviour.

## Consequences

- Sessions take longer and produce a durable handoff; later sessions can trust the
  result instead of re-deriving it.
- Known gaps become visible and reviewable, including GPU claims that were never
  executed.
- The baseline test count becomes a maintained number; changing it requires an
  explanation rather than a silent edit.
- Evidence can be wrong if written carelessly, so result files are reviewed like
  code — the convention reduces over-claiming but does not remove the need for
  honesty.

## Verification or follow-up

- `scripts/check_docs.py` is the executable link/index gate; a result file that
  claims a check it did not run is a process defect.
- Revisit if the gate list changes, or if a result file is found claiming a check
  that was not executed.

## Links

- [`docs/08-development.md`](../08-development.md) — verified baseline, testing
  strategy and how to report display versus GPU time.
- [`docs/decisions/0001-documentation-layering.md`](0001-documentation-layering.md)
  — why evidence lives beside the plan.
