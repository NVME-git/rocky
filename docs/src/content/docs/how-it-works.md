---
title: "How It Works, Commands & Config"
order: 3
---
## The pipeline & memory model

1. **Queue on commit (`rocky post-commit`):** Every commit quietly appends its SHA, message, and diff to a local SQLite queue — no LLM call, no slowdown.
2. **Session-end synthesis (`/rocky-review`):** Your coding agent reads the queued commits + conversation context, deduplicates against your existing PKG, extracts atomic topics, adds question banks and edges (`implies`, `depends_on`, `conflicts_with`), and marks the queue drained.
3. **FSRS spaced repetition:** Every topic tracks stability, difficulty, retrievability, and mastery (`recall_now = retrievability × mastery`). New unreviewed topics get a **48-hour grace period** so shipping code never immediately tanks your Rocky IQ.
4. **Your own words first & Pathfinder:** Flashcards and topic drawers highlight your own recorded answers and feedback; Rocky's reference answer collapses once you've scored well (`>= 0.65`). In the Explorer / Topic Detail drawer, the **Goal-Directed Pathfinder** charts the shortest path from topics you already own to any target gap.

---

## Agent skills

Invoke these inside Antigravity (AGY), Claude Code, or OpenCode:

| Skill | When to use | What it does |
|---|---|---|
| `/rocky-review` | End of session (default) | Runs `/rocky-checkpoint` then `/rocky-promptiq`, prints a 2-line summary |
| `/rocky-checkpoint` | After commits / CI | Extracts topics, questions, and edges from queued diffs |
| `/rocky-quiz` | Anytime | Studies due or named topics in `--mode quiz` (default), `--mode socratic`, or `--mode feynman` |
| `/rocky-promptiq` | Periodic / via review | Scores unscored prompts against the PromptIQ rubric |
| `/rocky-backfill` | Once on an existing repo | Seeds your PKG from historical git commits |

---

## CLI commands

### Daily & UI
* `rocky view` — Launches the local web UI (`ROCKY_BIND` / `ROCKY_TOKEN` supported for headless/remote use). Warns if local hooks or skills are behind the binary version.
* `rocky stats` — Prints PKG health (`Known`, `Fading`, `Gaps/weak`), weakest topic, and any hook/skill version mismatches.
* `rocky list [--domain ...] [--repo ...] [--json]` — Lists topics.
* `rocky inspect <topic>` — Shows full FSRS state, edges, and question bank for a topic.
* `rocky dedupe [--dry-run] [--auto]` — Merges near-duplicate topics.
* `rocky explore [--force]` — Refreshes the cached project summary.
* `rocky install <all|git|skills|hook|prompt>` / `rocky uninstall <...>` — Manages hooks and skills.

### Skill & automation primitives (no LLM calls)
`rocky due`, `rocky topic`, `rocky add-topic`, `rocky add-question`, `rocky add-edge`, `rocky review`, `rocky set-domain`, `rocky delete-topic`, `rocky context`, `rocky checkpoint <diff|mark|history>`, `rocky prompt*`.

*(Legacy standalone CLI LLM flows like `rocky diff` and `rocky quiz` remain available if you configure `[llm]` directly, though the agent-skill workflow is the default.)*

---

## Configuration

Rocky loads `~/.config/rocky/config.toml` (global) and `./.rocky.toml` (safe project-local overrides):

```toml
[llm]
provider = "claude"            # "claude" or "ollama" (only needed for standalone CLI mode)
model = "claude-sonnet-4-6"
ollama_base_url = "http://localhost:11434"

[session]
daily_budget = 3
min_gap_minutes = 120

[export]
pkg_dir = "~/.rocky/pkg"       # set to an Obsidian vault folder to sync Markdown notes

[edges]
reuse = "off"                  # "off" | "14d" | "5s"

[privacy]
strict = false                 # restrict external LLM calls on sensitive repos

[ui]
personality = true             # Rocky's voice and ASCII art

[sync]
enabled = false
auto_commit = true
remote = "origin"
branch = "main"
```

---

## Voice (spoken self-check)

The `🎤` button on flashcards in `rocky view` lets you speak your answer aloud and compare your own transcribed words against the card using local `whisper.cpp` (zero cloud calls).

Install local Whisper support:

```bash
curl -fsSL https://raw.githubusercontent.com/NVME-git/rocky/main/scripts/install-whisper.sh | bash
```

This adds a `[voice]` block to `~/.config/rocky/config.toml` pointing to `whisper-cli` and the downloaded local model.
