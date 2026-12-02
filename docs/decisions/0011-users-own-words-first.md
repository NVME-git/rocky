# 0011 — User's Own Words First (No AI Answer Graveyard)

Date: 2026-12-02 · Status: Accepted
Related: [0008 — Agent-side generic questions](0008-agent-generic-questions-and-canonical-persistence.md), [0010 — Zero-LLM Atlas and Agent Handoff](0010-zero-llm-atlas-and-agent-quiz-handoff.md)

## Context

When a personal knowledge graph displays AI-generated descriptions and reference answers front-and-center on every card, users fall into the passive recognition trap: reading a well-written AI explanation *feels* like knowing, turning the PKG into an **AI answer graveyard** rather than a mirror of genuine competence.

The same drift happens if Rocky expands into importing external syllabi, certificates, or third-party link collections — those accumulate vanity metrics and external prose instead of tracking what the user has actually articulated and shipped themselves.

## Decision

Adopt **"User's Own Words First"** as a permanent product rule across Rocky:

1. **Prioritize what the user themselves said, wrote, or shipped:**
   - Surface the user's own past quiz/Feynman answers (`reviews.answer`), spoken self-check transcripts, and real commit/code contexts front-and-center.
   - When a user completes a **spoken self-check** (🎤 in `rocky view`) and clicks `✗ / ~ / ✓ / ★`, persist their spoken transcript into `reviews.answer` via `POST /api/quiz/assess` so their own words accumulate on the topic over time.
2. **Tuck AI-generated reference prose behind an explicit reveal:**
   - Structural metadata (topic title, domain, project, FSRS recall, connections, and the question prompt) remains immediately visible.
   - Rocky's generated reference answers (`question_bank[].answer`) and generated topic summaries are **collapsed by default** behind an explicit toggle (`Show reference answer ▸` / `Show Rocky's summary ▸`). They remain accessible for fact-checking, never displayed front-and-center.
3. **No external credential/syllabus imports or external resource link managers:**
   - Every topic in Rocky comes from the user's own work (commits, sessions, conversations) and is governed by the same FSRS decay curve — nothing is permanently Known, and no external vanity imports dilute the graph.

## Consequences

**Positive:**

- Eliminates passive re-reading of AI prose; every flip card forces active recall and rewards articulating concepts in your own words.
- Spoken self-check transcripts become durable personal notes tied directly to the review history of each topic.
- Keeps Rocky lean, focused, and honest — a mirror of real competence rather than a bookmark manager or AI wiki.

**Negative:**

- Newly extracted topics with zero user answers yet have less visible prose on first glance until the user clicks to reveal Rocky's summary or records their first answer/spoken self-check.
