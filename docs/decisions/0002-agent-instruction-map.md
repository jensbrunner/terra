# 0002 — `AGENTS.md` is a short map, and agents load detail on demand

**Status:** Accepted  
**Date:** 2026-12-10  
**Scope:** `AGENTS.md`, nested instruction files, the active plan, and how an
agent is expected to reach deeper material

## Context

`AGENTS.md` is loaded for every agent session, so every line has a context cost
paid even by sessions that do not need it. Before T01 the file was a set of build
notes: it had commands but no map, no invariants and no route to the handbook.
The temptation is to fix that by appending everything — architecture, per-module
contracts, task status — until the map becomes an unmaintained manual that agents
skim and humans stop reviewing.

Terra already has the material to link to: the handbook, module docs, ADRs and
the active plan. The root file's job is to route, not to contain.

## Decision

`AGENTS.md` stays a short map. It contains only:

- one paragraph on what the repository is;
- the read-first route into the handbook and the active plan;
- the canonical verification, run, capture and benchmark commands;
- the workspace map (crate roles, dependency direction);
- the short invariant list, as one line each with a link to the ADR or chapter
  that owns the detail;
- boundaries (always / ask first / never);
- definition of done;
- the session protocol and current repository state.

It must not contain tutorials, per-module contracts, full command references,
task status, result narratives or duplicated handbook sections. When a fact
belongs elsewhere, add a link.

Keep the file to roughly two screens (about 150 lines). Growth beyond that needs
a reason and a link, not another paragraph.

Detail is loaded on demand:

- the active plan (`PLAN.md`) is the session handoff;
- the handbook chapter for the area is the deep reference;
- module docs sit beside the code being edited;
- ADRs are read when a change touches a recorded decision.

A nested `AGENTS.md` is allowed only when a subtree has rules that genuinely
differ from the root (for example a generated or vendored directory). It must be
linked from the root file, and it must not restate root rules.

## Rejected alternatives

- **A comprehensive root manual.** It is the failure mode above: expensive to
  load, hard to review, and guaranteed to drift from the code and handbook.
- **No root file; agents read `README.md`.** `README.md` is written for humans
  and omits boundaries, invariants and the session protocol.
- **One instruction file per crate, generated.** It duplicates the workspace map
  and creates several owners for the same facts.
- **Rely on the prompt or chat to carry context.** Not versioned, not reviewable,
  and lost between sessions.
- **Duplicate the invariant list in full in `AGENTS.md`, the handbook and each
  ADR.** Keep one-line statements in the map and a single owner for the
  explanation.

## Consequences

- An agent must follow one link to reach detail; that is cheaper than loading
  everything and keeps the entrypoint stable.
- Knowledge that is not linked from the map is effectively invisible to a fresh
  session. Adding a new entrypoint means updating `AGENTS.md` in the same change.
- Brevity must be defended: every addition should replace or link, not append.
- The invariant list is intentionally terse; the ADRs carry the failure modes.

## Verification or follow-up

- `scripts/check_docs.py` checks that links from `AGENTS.md` resolve and caps its
  size at 200 lines.
- Review if the file passes two screens, if a section starts explaining instead of
  routing, or if a session had to be told context that the map should have
  provided.

## Links

- [`AGENTS.md`](../../AGENTS.md) — the map itself.
- [`docs/decisions/0001-documentation-layering.md`](0001-documentation-layering.md)
  — where each kind of fact belongs.
- `PLAN.md` — the active plan and session entrypoint.
