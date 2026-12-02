# Rocky

```
██████╗  ██████╗  ██████╗██╗  ██╗██╗   ██╗
██╔══██╗██╔═══██╗██╔════╝██║ ██╔╝╚██╗ ██╔╝
██████╔╝██║   ██║██║     █████╔╝  ╚████╔╝
██╔══██╗██║   ██║██║     ██╔═██╗   ╚██╔╝
██║  ██║╚██████╔╝╚██████╗██║  ██╗   ██║
╚═╝  ╚═╝ ╚═════╝  ╚═════╝╚═╝  ╚═╝   ╚═╝

   Personal Knowledge Graph     ·     Stay sharp. Stay human.
```

> **What's your Rocky IQ?**
>
> A live 0–100 score of how well you actually understand the code your AI is shipping. Decays when you stop engaging. Climbs when you can answer for it.

Rocky exists for one reason: **to shine a light on blind spots in systems developers are responsible for — systems co-created with AI agents.**

📚 **[Full documentation →](https://nvme-git.github.io/rocky)**

---

## Why it exists

Every senior engineer knows the feeling: you stop writing something by hand, and six months later you can't remember how it works without looking it up. That's normal. That's how memory works.

What's new is the speed. AI tools don't just accelerate your output — they remove the need to think through problems entirely. You describe what you want, the AI writes it, you ship it. Fast. But the understanding that used to come from doing the work yourself? That doesn't happen anymore.

This is **AI skill atrophy** — and it compounds silently. You won't notice it until the day the AI gets it wrong and you can't tell.

---

## Install

**One-liner (Linux / macOS — prebuilt binary):**

```bash
curl -fsSL https://raw.githubusercontent.com/NVME-git/rocky/main/scripts/install.sh | sh
rocky install all
```

**Or with Cargo (any platform):**

```bash
cargo install --git https://github.com/NVME-git/rocky
rocky install all
```

That's it. Rocky's primary mode runs as **skills inside your coding agent** (**Antigravity / AGY**, **Claude Code**, or **[OpenCode](https://opencode.ai)**) — the agent's context window does the extraction. **No API key needed.** No Ollama. No daemon.

Don't have Rust? Use the one-liner above, get Rust from [rustup.rs](https://rustup.rs) (~2 min), or download a prebuilt binary from [Releases](https://github.com/NVME-git/rocky/releases).

For the standalone-CLI flow (Ollama or Anthropic API key), see [Installation → Alternative workflows](https://nvme-git.github.io/rocky/installation/) in the docs.

---

## What you actually do

Three steps. The first one is *work normally*.

```text
1. Open your coding agent (AGY, Claude Code, or OpenCode) in any project. Work on a real task.
   ──> Each commit silently queues its diff. Each prompt is logged.
       No interruption to your flow.

2. End of session, type:                /rocky-review
   ──> Umbrella skill: runs /rocky-checkpoint (extract topics from
       diffs + transcript) then /rocky-promptiq (rescore your recent
       prompts), prints a fused summary. The recommended default for
       interactive sessions.

3. When you're ready to drill, run:     rocky view
   ──> Browser opens to your zero-LLM Knowledge Atlas: live Rocky IQ,
       Knowledge Map, Review Queue (instant Flashcards + spoken self-check),
       Projects, Saga timelapse, and one-click "Quiz / Teach in Agent" handoff.
```

Deep Socratic quizzes, Teacher Mode, and Feynman Mode (explain without jargon) in your coding agent: type `/rocky-quiz`, `/rocky-quiz --mode teacher`, or `/rocky-quiz --mode feynman` (or paste a curated handoff copied from `rocky view`).
Adopting Rocky on an existing repo: type `/rocky-backfill` once.

For **CI / automation**, prefer the underlying skills directly: call `/rocky-checkpoint` after every push, and `/rocky-promptiq` on a slower cadence (e.g., weekly cron). `/rocky-review` is built for interactive wrap-ups; in CI it makes a single failure look like two.

---

## Where Rocky lives

| Surface | What it does |
|---|---|
| **Agent skills** | The five `/rocky-*` skills (AGY, Claude Code, OpenCode, or `.agents/skills/`) handle extraction, Socratic quizzing (`--mode quiz`, `--mode teacher`, `--mode feynman`), backfill, and PromptIQ rescoring — using your existing agent with zero extra API keys |
| **`rocky view`** (web UI) | Zero-LLM visual atlas — Dashboard, Knowledge Map, **Goal-Directed Pathfinder** (*Known → Target* primary + alt routes), Review Queue (**Frontier** adjacent-to-Known filter), **User's Own Words First** flashcards + spoken self-check (`whisper.cpp`), Saga timelapse, and one-click Agent Handoff |
| **Obsidian export** | Markdown notes with Dataview dashboards in your vault |
| **CLI** | All the primitives the skills compose (`due`, `list --domain/--repo`, `review`, `add-question`, `sync`) |

---

## Demo

A walkthrough video and a hosted example PKG are on the [Demo page](https://nvme-git.github.io/rocky/demo/) — click into the example before installing to feel the UI.

---

## How knowledge gets ranked

Rocky uses **FSRS** (the same family of spaced-repetition algorithm Anki moved to). Every topic has a `recall_now` score — `retrievability × mastery` — that combines freshness and how well you've actually been answering. Topics decay; Rocky surfaces the right ones at the right moments.

Your **Rocky IQ** is the rolling average across your PKG, scaled 0–100. It's the headline metric in the web UI.

---

## Sync & backup

Rocky version-controls your PKG with git so it's restorable on any machine.

```bash
rocky sync --init https://github.com/you/rocky-pkg.git
rocky sync --push                                       # commit + push
# on a fresh machine:
git clone https://github.com/you/rocky-pkg.git ~/.rocky
rocky restore
```

Full setup in [Sync & Backup](https://nvme-git.github.io/rocky/sync-and-backup/).

---

## Voice (spoken self-check)

Push-to-talk 🎤 button on Question Bank cards in `rocky view`: hold it, speak your answer, release — local `whisper.cpp` transcribes what you said and flips the card so you can compare your spoken answer against the ideal answer and self-score honestly (`✗ / ~ / ✓ / ★`) with zero LLM required. Nothing leaves the machine.

```bash
curl -fsSL https://raw.githubusercontent.com/NVME-git/rocky/main/scripts/install-whisper.sh | bash
```

Optional browser STT (Web Speech API) is opt-in and gated by `privacy.strict`. See [Voice](https://nvme-git.github.io/rocky/voice/).

---

## Open source. Team tier coming.

Rocky is free and open source for individuals — the entire flow above is and will remain Apache-2.0-licensed.

A **team tier** is on the roadmap: shared PKGs, manager dashboards, and a PR-gate that requires the author to demonstrate understanding of the topics introduced in their diff before it can merge. Designed for engineering leaders who want a measurable answer to "is the team actually keeping up with what AI is shipping?"

---

## Repo structure

```
rocky/
├── src/                          # Rust binary — the rocky CLI + web server
│   ├── main.rs                   # CLI entry, command dispatch, install/uninstall
│   ├── db.rs · node.rs           # PKG storage (SQLite) + topic model
│   ├── fsrs.rs                   # spaced-repetition scheduling
│   ├── server.rs · app.html      # `rocky view` axum server + bundled web UI
│   ├── teacher.rs · personality.rs   # LLM extraction + Rocky's voice
│   ├── promptiq.rs               # PromptIQ scoring
│   ├── sync.rs · obsidian.rs     # git PKG sync + Obsidian export
│   ├── voice.rs                  # whisper.cpp push-to-talk
│   ├── local_log.rs · session.rs # per-project queue + prompt log
│   └── config.rs                 # config + paths
│
├── skills/                       # Agent skills installed by `rocky install all`
│   ├── rocky-review/             # umbrella: runs checkpoint + promptiq end-to-end (default)
│   ├── rocky-checkpoint/         # extract topics from session diffs + transcript
│   ├── rocky-promptiq/           # PromptIQ scoring of recent prompts
│   ├── rocky-quiz/               # inline quiz on weakest topics
│   └── rocky-backfill/           # one-shot seed from existing git history
│
├── docs/                         # Astro static site → nvme-git.github.io/rocky/
│   ├── src/content/docs/         # markdown sources (one .md per section)
│   ├── src/components/           # HeroBlock, IqDial, Sidebar (vanilla, no framework)
│   ├── src/data/sections.ts      # single source of truth for sidebar order
│   ├── plugins/                  # remark + rehype plugins:
│   │                             #   :::details, ```youtube, terminal-chrome
│   ├── public/                   # PWA manifest, icons, favicon
│   └── decisions/                # ADRs (Nygard format)
│
├── scripts/
│   ├── install.sh                # one-liner binary installer (Linux / macOS + SHA-256 verify)
│   └── install-whisper.sh        # one-shot local STT install
│
├── .github/workflows/
│   └── pages.yml                 # Node 20 → npm ci → npm run build → upload docs/dist
│
├── Cargo.toml · Cargo.lock       # Rust crate
├── BACKLOG.md                    # planned + in-progress features
├── README.md                     # this file
└── .env.example                  # ANTHROPIC_API_KEY stub (only needed for non-agent flows)
```

---

## Architecture decisions

The major design choices — the rich-context pipeline, the FSRS-based recall model, the Rocky IQ score, the privacy mode, the agent-skill pivot — are recorded as ADRs in [`docs/decisions/`](docs/decisions/). Each ADR is one Nygard-style file: context, decision, consequences. Read those if you want to know *why* a thing is the way it is.

---

## License

Apache License 2.0 — see [LICENSE](LICENSE).

Copyright © 2026 Nabeel Vandayar. Apache-2.0 includes an explicit patent grant, which MIT does not — choosing it now keeps Rocky safe to depend on as the project (and any future team tier) grows.
