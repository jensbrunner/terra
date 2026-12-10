# 0001 — Documentation is layered, and each durable fact has one owner

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** how Terra stores durable knowledge: `README.md`, `AGENTS.md`, `docs/`,
module/item rustdoc, and `docs/decisions/`

## Context

The repository grew a substantial handbook (`docs/01`–`docs/10`) while the root
instructions stayed build notes, local code contracts were uneven, and the same
commands and invariants were restated in several places. Duplicated facts drift:
one copy is updated, the other silently becomes wrong. A single monolithic manual
is too expensive to load for every task, and rustdoc alone cannot explain
cross-crate behaviour or “why”.

The programme plan already states the intended layers and the “one owner per
fact” principle. This ADR records the layering as a standing constraint rather
than a one-off editorial preference.

## Decision

Documentation has distinct layers, each with an owner and a job:

| Layer | Owner | Job |
| --- | --- | --- |
| Human quick start | `README.md` | What Terra is, how to run it |
| Agent map | `AGENTS.md` | Short route into everything else |
| Deep narrative | `docs/01`–`docs/10` | Architecture, subsystem behaviour, formats, workflow |
| Local contracts | module `//!` and item `///` docs | Units, preconditions, invariants, hazards at the edit site |
| Decisions | `docs/decisions/` | Why a surprising, hard-to-reverse choice exists |
| Session evidence | the active plan's results file | What was verified, reviewed or not run |
| Phase evidence | the phase results file | Measured results and reproduction commands |

A durable fact lives in exactly one of these. Every other mention is a link or a
one-sentence summary with a pointer. Adding a fact means choosing its layer
first:

- local to one module or function → module/item docs;
- cross-crate behaviour or a workflow → the relevant handbook chapter;
- a constraint on future changes → an ADR;
- session evidence → the active plan's results file;
- a measured phase result → the phase results file.

If the same fact is needed in two places, the second place links to the first.
A duplicated fact is a defect, not redundancy.

## Rejected alternatives

- **One monolithic manual (or a very large `AGENTS.md`).** It forces every reader
  to pay the whole context cost and guarantees drift between the manual and the
  code. It also hides local contracts far from the code that enforces them.
- **Put everything in module rustdoc.** Good for API contracts, poor for
  cross-crate narrative and for decisions; rustdoc has no index of “why” and no
  natural place for task evidence.
- **A wiki or chat as the system of record.** Not versioned with the code, not
  readable by agents, and not reviewable in the same diff as the change.
- **Generate the narrative from code comments.** It reproduces the API and loses
  the invariants and rejected alternatives that make documentation useful.
- **Keep the handbook as the only source.** There is then no short entrypoint and
  no durable record of decisions; T01 and this programme exist because that
  failed in practice.

## Consequences

- Reviewers must ask “which document owns this fact?” before accepting a change.
- Links become load-bearing: a broken link is missing knowledge, not a cosmetic
  issue (`scripts/check_docs.py` enforces this).
- Small facts must stay local. Promoting a fact to an ADR or handbook chapter is
  a deliberate act with a maintenance cost.
- The handbook may describe current behaviour while an ADR explains why; keep
  them consistent, but do not merge them.
- Some apparent duplication is allowed: a one-line pointer plus a command is a
  route, not a second copy.

## Verification or follow-up

- `scripts/check_docs.py` enforces links, anchors and indexes; run it with every
  docs change.
- Prune duplication when you touch a section, not in a separate sweep.
- Revisit if a new documentation layer is proposed, or if the same fact is found
  in two owners twice in a row.

## Links

- [`docs/README.md`](../README.md) — handbook index and conventions.
- [`AGENTS.md`](../../AGENTS.md) — root map.
- [`docs/08-development.md`](../08-development.md) — where to make a change.
- [`docs/decisions/0002-agent-instruction-map.md`](0002-agent-instruction-map.md)
  — how the root map is kept short.
