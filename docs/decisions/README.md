# Architecture decision records

Terra records cross-cutting decisions in this directory. An ADR states a choice
that is hard to reverse, was not obvious from the code, and would plausibly be
undone by a future change. The record explains why the choice exists and what
must not be undone; the handbook explains how the system currently works.

**Format:** [`template.md`](template.md) — one page, decision first.
**Recorded:** documentation, agent-process, evidence, simulation and product
decisions (0001–0008).

## Index

| ADR | Decision | Status | Date |
| --- | --- | --- | --- |
| [0001](0001-documentation-layering.md) | Documentation is layered, and each durable fact has one owner | Accepted | 2026-12-10 |
| [0002](0002-agent-instruction-map.md) | `AGENTS.md` is a short map; agents load detail on demand | Accepted | 2026-12-10 |
| [0003](0003-verification-and-evidence.md) | A session is done only with recorded evidence, labelled verified, reviewed or not run | Accepted | 2026-12-10 |
| [0004](0004-physical-canonical-display.md) | Physical, canonical and display states are distinct | Accepted | 2026-12-10 |
| [0005](0005-revision-lifetimes.md) | Revision keys define independent one-way resource lifetimes | Accepted | 2026-12-10 |
| [0006](0006-seeded-determinism.md) | Seeded determinism and legacy parity are compatibility contracts | Accepted | 2026-12-10 |
| [0007](0007-max-mode.md) | Max mode is a first-class degraded representation | Accepted | 2026-12-10 |
| [0008](0008-checkpoint-v1-immutable.md) | Checkpoint version 1 is immutable without a migration | Accepted | 2026-12-10 |

Add one row per ADR, newest last. The table is the authoritative list; do not
keep a second copy elsewhere.

## Status vocabulary

| Status | Meaning |
| --- | --- |
| **Proposed** | Written for review. A recommendation, not a constraint: code and docs may not follow it yet. |
| **Accepted** | In force. Code, docs and reviews should follow it; a change that contradicts it needs a new ADR that supersedes it. |
| **Superseded by NNNN** | Kept for history. The named ADR replaces it; follow the replacement. |
| **Deprecated** | No longer guides new work, but the old decision may still explain existing code. Do not delete it. |

Only the user can accept a decision. An agent that is unsure writes **Proposed**
and records the open question in its session result.

## When to write an ADR

Write one when all of these hold:

- the decision crosses crate or documentation-layer boundaries, or constrains
  how future sessions work;
- reversing it later would be expensive or would silently change worlds,
  fixtures, saves or published behaviour;
- the reason is not obvious from the code or the local module docs;
- a plausible “cleanup” or refactor would undo it.

Do **not** use an ADR for:

- task status or handoff notes — record them in the active plan's results file
  or the session result;
- local contracts, units or preconditions — put them in the module `//!` and
  item `///` docs beside the code;
- a description of how the current code works — that belongs in the handbook
  (`docs/01`–`docs/10`);
- bug reports or follow-up work — record them in the session result file;
- every small implementation choice; a decision record that is always written
  stops being read.

## Writing and editing rules

- Name files `NNNN-kebab-decision-title.md` with a four-digit number, zero
  padded, and a title that states the decision as a sentence.
- Start with the decision. A reader who stops after the first paragraph must
  still know what was decided.
- Include the rejected alternatives a future agent would otherwise reintroduce.
- Keep it to roughly one page. Link to the handbook for detail instead of
  copying it.
- Never rewrite an accepted ADR's decision. Correct typos or factual errors, or
  write a new ADR with status **Accepted** and mark the old one
  **Superseded by NNNN**.
- ADRs are not a changelog: date them, do not narrate the discussion that led to
  them.

## Related

- `docs/README.md` — handbook index.
- `AGENTS.md` — agent map.
- `PLAN.md` — active visual sharpness plan and session entrypoint.
