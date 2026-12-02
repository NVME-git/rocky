# Architecture Decision Records

ADRs live in [`decisions/`](decisions/). Each file captures one decision in the [Michael Nygard ADR format](https://github.com/joelparkerhenderson/architecture-decision-record): context, decision, consequences. ADRs are *historical* — when a decision is reversed, write a new ADR that supersedes the old one rather than editing the old file.

The index lives here (one level up from `decisions/`) so that the ADR directory contains only numbered files — Structurizr's `!adrs` directive requires every file in the directory to follow the `NNNN-title.md` convention.

## Index

| # | Title | Status |
|---|---|---|
| [0001](decisions/0001-rich-context-pipeline.md) | Rich-context pipeline (explore + queue + session-end) | Accepted |
| [0002](decisions/0002-dedup-and-question-bank.md) | Layer-1 dedup + question bank with rotation | Accepted |
| [0003](decisions/0003-llm-resilience.md) | LLM resilience: timeouts, retries, lenient parsing | Accepted |
| [0004](decisions/0004-config-paths-and-privacy.md) | Config layout, ROCKY_HOME, and privacy.strict | Accepted |
| [0005](decisions/0005-rocky-iq-and-ui.md) | Rocky IQ score + sidebar UI redesign | Accepted |
| [0006](decisions/0006-voice-architecture.md) | Voice architecture (planned for v0.2) | Proposed |
| [0007](decisions/0007-skill-only-extraction-and-promptiq.md) | Skill-only extraction + PromptIQ as a co-equal KPI | Accepted |
| [0008](decisions/0008-agent-generic-questions-and-canonical-persistence.md) | Agent-side generic questions & canonical persistence | Accepted |
| [0009](decisions/0009-queue-mode-as-default-install.md) | Queue-mode as the only post-commit hook | Accepted |
| [0010](decisions/0010-zero-llm-atlas-and-agent-quiz-handoff.md) | Zero-LLM atlas UI and agent-chat quiz / teacher handoff | Accepted |
| [0011](decisions/0011-users-own-words-first.md) | User's own words first (no AI answer graveyard) | Accepted |
| [0012](decisions/0012-goal-directed-pathfinding.md) | Goal-directed learning pathfinding (Known → Target) | Accepted |

## Convention

When adding a new ADR:

1. Number it sequentially (next is `0013-...`).
2. Use kebab-case for the title slug.
3. Status starts as `Proposed` and moves to `Accepted` once the work lands. Use `Superseded by NNNN` to retire one.
4. Keep it tight — context is *why this even came up*, not project background. Decision is *what we chose*. Consequences include positive AND negative — if there are no costs, the ADR is incomplete.

## Discoverability

Rocky's `rocky explore` command reads `docs/architecture/`, `docs/decisions/`, and similar directories. Adding ADRs here makes them part of the project context that future quiz questions are grounded in.
