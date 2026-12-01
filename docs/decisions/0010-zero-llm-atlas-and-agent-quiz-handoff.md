# 0010 — Zero-LLM Atlas UI and Agent-Chat Quiz / Teacher Handoff

Date: 2026-11-30 · Status: Accepted
Related: [0005 — Rocky IQ and UI](0005-rocky-iq-and-ui.md), [0007 — Skill-only extraction](0007-skill-only-extraction-and-promptiq.md), [0008 — Agent-side generic questions](0008-agent-generic-questions-and-canonical-persistence.md)

## Context

`rocky view` currently bundles two fundamentally different jobs into one browser app:

1. **Visual Knowledge Atlas & Curation** — Dashboard (Rocky IQ + PromptIQ), Knowledge Map (PixiJS graph), Review Queue (search, domain/project filters, recall bars), Projects, Saga timelapse, and Recycle Bin.
2. **Embedded LLM Quiz & Study-Chat Surface** — free-text answer grading (`POST /api/quiz/evaluate`), on-demand question generation (`POST /api/topic/generate-questions`), and paste-back study-chat enrichment (`POST /api/lessons`).

In practice, the embedded LLM surface in `rocky view` creates four recurring friction points:

- **Duplicate LLM setup & cost:** Even though Rocky's primary workflow (ADR 0007) runs inside a coding agent (AGY, Claude Code, OpenCode) with zero API key required, opening `rocky view` to grade a quiz or enrich a topic still requires configuring a *second* LLM (`ANTHROPIC_API_KEY` or local Ollama).
- **No live session or codebase context:** The web UI only sees stored `description` + `contexts` strings. It cannot inspect the user's open files, recent git diff, or current debugging session — whereas the user's coding agent already has full workspace context.
- **Shallow single-turn teaching:** A single Q&A textarea cannot support real multi-turn Teacher Mode (analogies, Socratic follow-ups, live code walk-throughs). Attempting to work around this led to the paste-back `Capture a study chat` ceremony (`/api/lessons`), which requires copy-pasting transcripts from another chat back into Rocky and paying for a second LLM pass.
- **Disproportionate maintenance surface:** LLM endpoints, prompt formatting, voice-to-LLM grading, and lesson enrichment drive a large share of the complexity in `src/server.rs` and `src/app.html`, despite delivering a weaker conversational experience than `/rocky-quiz` inside the user's agent.

At the same time, `rocky view` does two things *far better* than a text chat:

- **Curating from a large PKG (400+ topics):** Visual filtering by domain, repo, recall band, and graph neighbourhood makes picking what to study next effortless.
- **Rapid Anki-style flashcard reps:** Zero-typing, 1-click flip (`tap to reveal` → `✗ / ~ / ✓ / ★`) takes 5 seconds per card and requires no LLM at all.

## Decision

Adopt the **Hybrid Split (Option C)**: make `rocky view` a **zero-LLM visual atlas, topic curator, and instant self-assessment flashcard tool**, and make the user's **coding agent chat (`/rocky-quiz`)** the single surface for conversational quizzing, free-text grading, and Teacher Mode.

Concretely:

1. **`rocky view` drops its runtime LLM dependency:**
   - Remove the free-text LLM grading textarea (`#llm-section`), `POST /api/quiz/evaluate`, `POST /api/topic/generate-questions`, and `POST /api/lessons` enrichment from the default web UI flow.
   - Keep **self-assessment flashcards** (`POST /api/quiz/assess`, `✗ / ~ / ✓ / ★` flip cards in both the Detail Panel and the Review Queue's "Flashcard Drill" modal) plus **spoken self-check** (holding 🎤 transcribes locally via `whisper.cpp` on `/api/transcribe`, flips the card, and displays the user's spoken transcript alongside the ideal answer so they can self-score honestly — zero LLM required).
   - Remove the startup warning *"LLM quiz disabled (no API key)"* from `rocky view`; the web UI is now complete out of the box with zero provider config.
2. **Add first-class "Curate → Agent Handoff" in `rocky view`:**
   - Allow multi-selecting topics in the **Review Queue** (and single-topic / project / domain handoff from the **Detail Panel** and **Projects** cards).
   - Provide a **Quiz in Agent** and **Teach me in Agent** action that copies a ready-to-paste slash command with exact topic names/IDs, e.g.:
     ```text
     /rocky-quiz --mode teacher "Signed Manifest Inside Zip Archive" "SQLite WAL Mode"
     ```
   - Clicking the button copies the prompt cleanly to the clipboard with a toast confirmation so the user pastes directly into AGY, Claude Code, or OpenCode.
3. **Upgrade `/rocky-quiz` (`skills/rocky-quiz/SKILL.md`) with explicit modes & curated topic lists:**
   - Support **curated topic lists** (explicit topic names/IDs, `--domain <D>`, `--repo <R>`) in addition to the default weakest-first `rocky due --limit 3`.
   - Support **`--mode teacher`** (Socratic teaching: explain the mental model using live repo context first, check intuition with targeted follow-ups, fill gaps, then persist via `rocky record-review` and optionally `rocky add-question`).
   - Support **`--mode feynman`** (Feynman Technique: user explains the topic in plain English without jargon while the agent plays a sharp curious student probing hand-waving and blind spots, then records honest mastery via `rocky review` and optional `rocky add-question`).
   - Support **`--mode quiz`** (default: cold recall question first, grade free-text answer, record review).
4. **Keep standalone CLI (`rocky diff`, `rocky quiz`) intact for non-agent users:**
   - `Teacher` (`src/teacher.rs`) remains available for standalone CLI commands when a user explicitly configures Ollama or `ANTHROPIC_API_KEY`, but `rocky view` no longer constructs or depends on `Teacher`.

## Consequences

**Positive:**

- **Zero-config `rocky view`:** No API key, no Ollama, no degraded "LLM disabled" banner. Every feature in `rocky view` works immediately for every user.
- **Better learning & teaching:** Conversational quizzes and Teacher Mode happen inside the agent that already has the user's live codebase, git diff, and subscription — eliminating paste-back friction.
- **Curate visually, learn conversationally:** Users get the best of both worlds — visual discovery across 400+ topics + 5-second Anki flip cards in the browser, and deep Socratic dialogue in chat.
- **Smaller, safer server surface:** Removing LLM-invoking HTTP endpoints from `src/server.rs` eliminates API-credit-abuse risk, long blocking Ollama HTTP calls inside Axum, and ~400+ lines of UI/server plumbing.

**Negative:**

- **One-step copy/paste handoff:** Until agent harnesses expose a universal deep-link URI to launch a skill in an active chat, handing off curated topics from `rocky view` to the agent requires clicking "Copy" and pasting into chat.
- **Standalone browser-only users lose in-browser free-text grading:** Users who never open a coding agent and relied on `rocky view` + Ollama to type prose answers in the browser will now use self-assessment flip cards in `rocky view` or run `rocky quiz` in the terminal.
- **Browser push-to-talk voice narrows in scope:** Without a prose answer box in `rocky view`, browser Whisper transcription is either retired or repurposed for spoken self-check / CLI `rocky quiz --voice`.
