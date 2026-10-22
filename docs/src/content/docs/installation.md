---
title: "Installation"
order: 2
---
Rocky is a single binary with no external dependencies. You download it and it just works.

## Requirements

- A terminal
- **Antigravity (AGY)**, **Claude Code**, or **[OpenCode](https://opencode.ai)** — Rocky's primary mode runs as skills inside your coding agent, using its context window for extraction. Rocky itself doesn't call an LLM in this flow, so **no API key is needed**.

For workflows outside an agent session — running `rocky` from a terminal, or a plain post-commit hook without agent skills — you can optionally configure a standalone LLM provider. See **Alternative workflows** at the bottom of this page.

## Option 1: One-liner install (Linux / macOS)

```bash
curl -fsSL https://raw.githubusercontent.com/NVME-git/rocky/main/scripts/install.sh | sh
```

Downloads the prebuilt binary for your OS/architecture (`x86_64` or `arm64`), verifies its SHA-256 checksum, and installs it to `~/.local/bin/rocky`.

## Option 2: Install with Cargo

If you have Rust installed:

```bash
cargo install --git https://github.com/NVME-git/rocky
```

This downloads, compiles, and installs Rocky in one step. It will be available as `rocky` from anywhere on your system.

> **Don't have Rust?** Use Option 1 above, or install Rust from [rustup.rs](https://rustup.rs) (~2 minutes).

## Option 3: Download a prebuilt binary manually

Go to the [Releases page](https://github.com/NVME-git/rocky/releases) and download the binary for your operating system.

**Linux / macOS:**
```bash
chmod +x rocky
mv rocky ~/.local/bin/rocky
```

**Windows:** Move `rocky.exe` somewhere and add that folder to your PATH.

---

## Verify the installation

```bash
rocky stats
```

You should see a banner and an empty PKG:

```
  Rocky · Personal Knowledge Graph
  ──────────────────────────────────────

  Total topics:  0
  Known:         0
  Fading:        0
  Gaps/weak:     0

  PKG is empty. Let us begin science, question?
```

---

## Set up your coding agent (recommended)

This is the canonical Rocky workflow. One command wires up the five skills across all detected coding agents (`~/.gemini/config/skills/` for Antigravity/AGY, `~/.claude/skills/` for Claude Code, `~/.config/opencode/skills/` for OpenCode), the prompt-logging hook, and the queue-mode git post-commit hook:

```bash
rocky install all
```

To also install the skills into the current repository's `.agents/skills/` directory (portable across workspace-aware agents):

```bash
rocky install all --workspace
```

`rocky install all` installs these five skills:

- `/rocky-review` — umbrella skill: runs `/rocky-checkpoint` followed by `/rocky-promptiq` and prints a fused summary.
- `/rocky-checkpoint` — end-of-session: read recent diffs + transcript, synthesize project context if missing (`rocky context --set`), extract topics with **generic question banks** (no repo-specific identifiers), and merge into the PKG.
- `/rocky-quiz` — Socratic review inside your coding agent session, picking from the canonical question bank.
- `/rocky-backfill` — one-shot seeder for projects that already had history when Rocky was installed.
- `/rocky-promptiq` — re-evaluates your recent prompts and produces a PromptIQ score with feedback.

It also enables prompt logging so the skills can see your session transcript, and rewires the git post-commit hook so commits queue diffs (which `/rocky-checkpoint` drains) instead of running an LLM directly.

Granular install options if you want pieces individually:

```bash
rocky install skills              # install skills into detected global agent dirs
rocky install skills --workspace  # also install into <repo>/.agents/skills/
rocky install hook                # just the agent prompt-logging hook
```

You're ready. Head to **Quick Start** for your first session.

---

:::details Alternative workflows (standalone CLI without an agent)
These are for when you want Rocky to run outside an agent session — say, a plain `git commit` triggers `rocky diff`, or you run `rocky quiz` from a terminal without Claude Code open. Rocky needs its own LLM provider to do this.

### Plain git post-commit hook

Skip the queue mode and have `rocky diff` run directly after each commit:

```bash
rocky install        # or: rocky install git
```

Requires a provider configured below.

### Provider option A: Ollama (free, runs locally)

The recommended standalone provider. Local, free, no API key.

1. Install Ollama from [ollama.com](https://ollama.com)
2. Pull a model:

```bash
ollama pull qwen2.5-coder:7b
```

3. Create `~/.config/rocky/config.toml`:

```toml
[llm]
provider = "ollama"
model = "qwen2.5-coder:7b"   # or "llama3.1:8b" for general-purpose
```

See the **Configuration** page for model recommendations by GPU VRAM.

### Provider option B: Anthropic (Claude API)

Use this if you don't want to run a local model and you'd rather pay per-token.

1. Get an API key from [console.anthropic.com](https://console.anthropic.com)
2. Set it in your environment:

```bash
# Add to ~/.bashrc or ~/.zshrc
export ANTHROPIC_API_KEY=sk-ant-your-key-here
```

Or create a `.env` file in your project directory.

### Legacy: per-turn Stop hook

```bash
rocky install stop
```

Auto-extraction on every Claude turn via Ollama. Not wired by `claude-all` — the per-turn latency was a real complaint — but available as opt-in.

> Coming from a Rocky version that wrote `~/.rocky/.rocky.toml`? It auto-migrates on first run.

:::
