---
title: "Why Rocky Exists"
order: 1
---
**You can outsource research, code writing, and conceptual modeling to AI agents — but you cannot outsource your own understanding, judgment, or responsibility.**

Understanding comes first, then judgment, then responsibility. Rocky exists to fight AI skill atrophy and keep you honest about the decisions and judgment calls your agents act on behalf of.

![Rocky Dashboard](screenshots/rocky-dashboard.png)

---

## The problem: silent delegation

Every engineer knows what happens when you stop writing something by hand: months later, you can no longer reason about it from scratch. With coding agents, that drift happens at 10x speed. You describe the outcome, the agent writes the implementation, tests pass, and you ship.

The danger isn't that AI writes bad code. The danger is **losing the mental model of the trade-offs you signed off on** — until the day an agent makes a subtle wrong call and you don't have the grounding to catch it.

Rocky treats your codebase as a mirror of the judgment calls you've made, and uses spaced repetition (**FSRS**) to surface what is actually fading before it becomes a blind spot.

---

## Core principles

* **Your own words first:** Rocky is not an AI-answer graveyard. Your own explanations and recorded answers stay front-and-center; Rocky's reference answers collapse out of the way once you've shown you know them.
* **Three distinct ways to test yourself:**
  * **Quiz** (`--mode quiz`): cold recall first, no lesson upfront. Answer, get graded, and only unpack what you missed.
  * **Socratic** (`--mode socratic`): the agent reads your live code and walks you through the mental model with guiding questions.
  * **Feynman** (`--mode feynman`): you explain the concept in plain English with zero jargon while the agent probes blind spots.
* **Local-first by default:** Everything lives in SQLite and Markdown on your machine. `rocky view` bundles its own assets (including D3 and PixiJS) with zero external CDN calls.

---

## The loop

```bash
rocky install all        # one-time setup: git queue hook, prompt hook, and agent skills
# ... work normally with your coding agent ...
# at session end:  /rocky-review   (checkpoints commits + scores recent prompts)
# when studying:   /rocky-quiz     (or open `rocky view` in your browser)
```

Ready to set it up? Head to **[Install & Quick Start →](/rocky/quick-start/)** or see the **[Demo →](/rocky/demo/)**.
