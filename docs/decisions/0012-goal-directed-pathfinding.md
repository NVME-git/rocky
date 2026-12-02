# 0012 — Goal-Directed Learning Pathfinding (Known → Target)

Date: 2026-12-02 · Status: Accepted
Related: [0005 — Rocky IQ and UI](0005-rocky-iq-and-ui.md), [0010 — Zero-LLM Atlas and Agent Handoff](0010-zero-llm-atlas-and-agent-quiz-handoff.md), [0011 — User's Own Words First](0011-users-own-words-first.md)

## Context

Once a user's PKG grows to hundreds of topics, sorting strictly by lowest `recall_now` or recency does not answer *"I want to understand **X** for what I'm working on right now — where should I start?"*

The **Frontier** filter (weak topics 1-hop adjacent to Known topics) helps at 1 hop, but users often want to pick a specific target topic 2–4 hops away and see a constructive stepping-stone path from what they already know well.

## Decision

Add a **zero-LLM Goal-Directed Pathfinder** directly inside `rocky view` (on every Topic Detail Panel):

1. **Primary + Alternative Paths (Known → Target):**
   - Run a weighted shortest-path search (Dijkstra) over `DATA.edges` backwards from the selected target to **Known** nodes (`recall_now >= 0.60`), preferring prerequisite edges (`depends_on`, `part_of`) and higher-recall stepping stones.
   - Surface the **Primary** recommended route plus up to **2 Alternative routes** starting from distinct Known anchors so the user can choose the angle that best matches their current focus.
2. **Graceful Edge-Case Feedback:**
   - **Already Known (`recall >= 0.60`):** Inform the user they already own this topic and suggest **Feynman Mode** to stress-test it.
   - **Steep cliff on path:** Highlight the lowest-recall bottleneck step so the user knows where the real hurdle is.
   - **Disconnected / No Known anchor exists:** Report clearly that no path in the PKG connects what they already know to the target yet, and offer a one-click **Bridge in Agent** handoff (`/rocky-quiz --mode teacher "<Target>"`) so their coding agent can bridge the gap using live codebase context.
3. **One-Click Execution of the Path:**
   - Any computed path can be loaded straight into the Knowledge Map's **📍 Chart**, drilled via **Flashcards**, or handed off in prerequisite order to **Teach Path** (`/rocky-quiz --mode teacher ...`) or **Feynman Path** (`/rocky-quiz --mode feynman ...`).

## Consequences

**Positive:**

- Turns Rocky from a passive decay list into an active, goal-directed study navigator grounded 100% in the user's own graph.
- Runs instantaneously in-browser with zero LLM calls and zero new backend endpoints.
- Disconnected targets give honest, constructive feedback rather than inventing fake prerequisites.

**Negative:**

- Path richness depends on graph edge density (`depends_on`, `part_of`, `implies`). Sparse clusters will frequently hit the "no path yet" state until the user enriches edges via `/rocky-checkpoint` or `rocky add-edge`.
