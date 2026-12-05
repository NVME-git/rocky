---
title: "Install & Quick Start"
order: 2
---
Rocky is a single Rust binary with zero runtime dependencies. Install it once, wire your hooks and skills, and you're ready.

---

## 1. Install the binary

### Quick install (macOS / Linux)

```bash
curl -fsSL https://raw.githubusercontent.com/NVME-git/rocky/main/scripts/install.sh | sh
```

### From source (Cargo)

```bash
cargo install --git https://github.com/NVME-git/rocky
```

*(Or inside a cloned checkout: `cargo install --path . --locked`.)*

---

## 2. Wire your agent & repo

Run `rocky install all` inside a git repository:

```bash
rocky install all
```

This does four things in one shot:
1. Installs the **5 skills** (`rocky-review`, `rocky-checkpoint`, `rocky-quiz`, `rocky-promptiq`, `rocky-backfill`) across detected agents (Antigravity / AGY, Claude Code, OpenCode — pass `--workspace` to also install into `.agents/skills/`).
2. Installs a lightweight **git `post-commit` hook** (`rocky post-commit`) that queues commit diffs in milliseconds with **zero LLM calls**.
3. Installs the **agent prompt hook** (`rocky hook`) and enables prompt logging for the current repo.
4. Stamps the installed hook and skills with the current Rocky version so `rocky stats` / `rocky view` can warn you if a repo's hook or skills ever fall behind your binary.

If you want pieces individually, use `rocky install git`, `rocky install skills`, `rocky install hook`, or `rocky install prompt`.

---

## 3. Your first session

1. **Work normally** with your coding agent and make commits as usual.
2. **At the end of your session**, run **`/rocky-review`** inside your agent:
   * First runs **`/rocky-checkpoint`** to drain queued commits, deduplicate topics, and generate question banks + graph edges.
   * Then runs **`/rocky-promptiq`** to evaluate your recent prompts and surface patterns to tighten.
3. **Drill or explore anytime:**
   * Run **`/rocky-quiz`** (or `--mode socratic` / `--mode feynman`) right inside your agent.
   * Or run **`rocky view`** in your terminal to open the local web atlas (`Dashboard`, `Explorer`, `Review Queue`, `Topic Detail` with Goal-Directed Pathfinder, and browser flashcards).

Already have a repo with lots of commit history? Run **`/rocky-backfill`** once to seed your Personal Knowledge Graph from past commits.
