---
title: "Quick Start"
order: 3
---
This walks you through your first session with Rocky in about 5 minutes — using the recommended coding agent flow (Antigravity / AGY, Claude Code, or OpenCode).

> Haven't installed yet? Start at **Installation** — `rocky install all` wires up everything you need before this page makes sense.

---

## Step 1: Work normally with your AI agent

Open your coding agent (AGY, Claude Code, or OpenCode) in a project, work on a real task. Don't change anything about your normal flow.

Behind the scenes:

- **Each commit** silently appends its diff to `./.rocky/queue/`. No LLM call on commit — there's no interruption to your flow.
- **Each prompt** is appended to `./.rocky/prompts.jsonl`. The skills will read this transcript later to ground topic extraction in your actual session.

After a real chunk of work, you'll have a queue and a transcript ready for extraction.

---

## Step 2: End of session — review

In the same Claude Code session, type:

```
/rocky-review
```

This is the recommended default. It's an **umbrella skill** that runs two passes back-to-back:

1. `/rocky-checkpoint` — reads the queued diffs + your prompt transcript, identifies new concepts, and writes them to your PKG with a four-question bank each (generic enough that the same topic resurfacing in a different project still matches).
2. `/rocky-promptiq` — rescores the prompts you've used in this session for prompting quality, with one-line feedback per prompt.

You get one fused two-line summary at the end — what you learned and how you asked.

**Underneath, both can be called individually.** For CI / automation that runs after every push, prefer the underlying skill directly so failures stay isolated to their own queue:

```
/rocky-checkpoint    # CI: every push
/rocky-promptiq      # CI: weekly cron (slower cadence)
```

What you get from the checkpoint pass:

- **New nodes** for each distinct concept the session introduced.
- **Updated nodes** when something already in your PKG appeared again — Rocky bumps the encounter count and refreshes its weighting.
- **Cross-project dedup** — the same idea across two projects becomes one node with multiple `repos[]` entries, not two duplicates.

No LLM cost on the Rocky side. The agent's own context window does the extraction.

---

## Step 3: Explore, Flashcard Drill & Curate in Rocky View

```bash
rocky view
```

A local server starts on `127.0.0.1:<random-port>` with a per-launch session token (`/?token=...`) and opens your **Dashboard** — **zero API key and zero Ollama required**. The first thing you see is your **Rocky IQ** (0–100) alongside **PromptIQ** and your domain health.

`rocky view` is your **visual atlas and topic curator**:
- **User's Own Words First (ADR 0011):** Topic dossiers and flip-card backs put **your own recorded answers and spoken transcripts** front-and-center — Rocky's AI-generated summaries and reference answers stay collapsed behind explicit `Show reference answer ▸` toggles so Rocky never becomes an AI answer graveyard.
- **Instant Flashcards & Spoken Self-Check:** Click **Flashcards (5)** in the Review Queue (or tap any Question Bank card) to flip and self-score with `✗ / ~ / ✓ / ★`. Hold **🎤** to speak your answer aloud — local `whisper.cpp` transcribes it and saves your spoken words into your review history when you score.
- **Goal-Directed Pathfinding (ADR 0012):** Open any topic's dossier to see **`🧭 Path from Known`** — the shortest stepping-stone route (plus up to 2 alternative anchors) from topics you already own (`≥ 60%`) to your target, with bottleneck callouts and 1-click **Chart on Map**, **Flashcards**, **Teach Path**, or **Feynman Path**. If no path exists yet, Rocky tells you honestly and offers **Bridge in Agent**.
- **Curate → Agent Handoff:** Filter the Review Queue by domain/project/Frontier or chart a cluster on the Knowledge Map, then click **Copy Agent Quiz**, **Copy Teacher**, or **Copy Feynman** to hand your exact curated topics to AGY, Claude Code, or OpenCode.

### Dashboard

Rocky IQ and PromptIQ banners with live scores, sparklines, domain health, and recent activity.

![Dashboard](screenshots/rocky-dashboard.png)

### Knowledge Map

Interactive 2-hop "wormhole" graph — bounded to ~28 nodes on screen at a time regardless of PKG size. Click any node to warp focus, or toggle **📍 Chart** to select a custom pathway and launch **Flashcards** or **Teach in Agent**.

![Knowledge Explorer](screenshots/rocky-explore.png)

### Review Queue

Searchable, filterable list of every topic (by domain, project, recall band, **🧭 Frontier (next to Known)**, or 48h grace period). Use **Frontier** + **Most connected to Known** to surface weak topics sitting directly on the edge of concepts you already own (with `↳ next to <Known Topic>` badges). One click launches **Flashcards (5)** or copies a curated **Agent Quiz** / **Teacher** / **Feynman** prompt.

![Review Queue](screenshots/rocky-queue.png)

The **Saga** tab is a cinematic timelapse of your knowledge graph growing over time — unlocked as a reward after consistent reviewing.

---

## Step 4: Deep Socratic Quiz, Teacher Mode & Feynman Mode in your Agent

Paste a handoff from `rocky view` — or invoke `/rocky-quiz` directly inside AGY, Claude Code, or OpenCode:

```text
/rocky-quiz                                          # 3 weakest topics (Quiz Mode)
/rocky-quiz --mode teacher "SQLite WAL Mode"         # Socratic Teacher Mode with live repo context
/rocky-quiz --mode feynman "SQLite WAL Mode"         # Feynman Mode: teach the agent in plain English without jargon
/rocky-quiz --domain Security --repo rocky           # filtered drill
```

Your coding agent already has your subscription, your open files, and your recent git history — so it can teach with real code examples, grade free-text answers honestly, add new cards (`rocky add-question`), and persist reviews (`rocky review`) so your FSRS schedule and Rocky IQ update immediately.

---

## What happens over time

Rocky uses FSRS — the same family of spaced-repetition algorithm Anki moved to. Topics you know well decay slowly. Topics you barely know decay fast. Over time, Rocky surfaces the right things at the right moments without spamming you.

Your **Rocky IQ** is built from `recall_now = retrievability × mastery` averaged across your PKG. It moves down when you stop engaging and up when you can answer for what you've shipped. There's no daily cap on `/rocky-review` or `rocky view` — you control when you extract and when you review.

---

:::details Alternative workflows (without an agent)
If you're not in an agent session and still want to use Rocky, the original commands still work — they just need a standalone LLM provider configured (see **Installation → Alternative workflows**).

### Pre-task quiz

```bash
rocky "add user login with JWT tokens to my Express API"
```

Rocky extracts topics from the description and quizzes you on anything new or fading — before you've touched a line of code.

### Post-commit quiz

```bash
rocky diff           # last commit
rocky diff HEAD~3    # specific commit
rocky diff --staged  # before committing
```

### On-demand terminal quiz

```bash
rocky quiz           # full review
rocky quiz "redis"   # search and pick topics
```

### Q&A options (terminal)

At any question:

- **Type your answer** and press Enter
- **Press Enter** with nothing — skip and queue for later
- **`s`** — simpler — regenerate at lower difficulty
- **`h`** — harder — regenerate with edge cases
- **`c`** — clue — short hint
- **`t`** — teach me — reveal the ideal answer (records 0.0)
- **`x`** — delete the topic (Rocky confirms first)

Rocky View has the same options as buttons in the quiz modal.

:::
