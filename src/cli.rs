use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "rocky",
    about = "Rocky — Personal Knowledge Graph\n\n  You observe. Question?\n\n  Quiz yourself on what your AI agent just built so you never lose the thread.",
    after_help = "\
Commands by purpose:

  USER             stats · quiz · view · diff · dedupe · explore · feedback
  READ & INSPECT   list · inspect · edges · queue · logs · prompt-iq · config
  SKILL            topic · add-topic · add-question · delete-topic · set-domain
                   · review · due · context · checkpoint · prompt · prompt-eval · prompts
  SETUP & SYNC     install · uninstall · sync · restore · export
  MAINTENANCE      delete · backfill · classify
  HOOKS (auto)     hook · post-commit

Run `rocky <command> --help` for details on any command.\n"
)]
pub struct Cli {
    /// Task description to analyze before starting work
    pub task: Option<String>,

    /// After-mode: review topics from a completed task or commit message
    #[arg(long, value_name = "MSG")]
    pub after: Option<String>,

    #[command(subcommand)]
    pub subcommand: Option<Cmd>,
}

#[derive(Subcommand)]
pub enum Cmd {
    // ── User commands ───────────────────────────────────────────────────────
    /// Show PKG stats
    Stats,
    /// On-demand quiz — general review, or search for specific topics
    Quiz {
        /// Search for specific topics to quiz (substring match). Omit for full review.
        topic: Option<String>,
        /// Look back N hours for prompt context (default: 24)
        #[arg(long, default_value = "24")]
        hours: u32,
        /// Voice mode: reads questions aloud (TTS) and transcribes mic input for answers.
        /// Requires [voice] provider = "whisper-cpp" in config and arecord (Linux) or rec/sox (macOS).
        #[arg(long)]
        voice: bool,
    },
    /// Open the interactive knowledge graph + Saga in the browser
    View,
    /// Edit ~/.rocky/FEEDBACK.md in $EDITOR — append your thoughts on Rocky.
    /// The same file is shown in the web view's Feedback tab.
    Feedback,
    /// Analyze a git diff and quiz on topics found in the code changes
    Diff {
        /// Git ref to diff against HEAD (e.g. HEAD~1, main). Defaults to last commit.
        #[arg(value_name = "REF")]
        git_ref: Option<String>,
        /// Analyze staged changes instead of a commit
        #[arg(long)]
        staged: bool,
    },
    /// Find and interactively merge near-duplicate topics in your PKG.
    /// Scans all topics for word-overlap candidates, then lets you decide which to keep.
    Dedupe {
        /// Preview candidates without making any changes.
        #[arg(long)]
        dry_run: bool,
        /// Pre-filter candidates using the LLM before showing them to you (slower but more precise).
        #[arg(long)]
        auto: bool,
    },
    /// Build a project context summary from CLAUDE.md, README, docs, and recent commits.
    /// Used as grounding context for question generation. Run once per project.
    Explore {
        /// Re-summarise even if a recent context exists
        #[arg(long)]
        force: bool,
        /// Suppress output
        #[arg(long)]
        quiet: bool,
        /// Print the stored project context for the current dir without regenerating
        #[arg(long)]
        show: bool,
    },

    // ── Read & inspect ──────────────────────────────────────────────────────
    /// List all topics in your PKG. Optionally pass a name to print one topic's
    /// full record as JSON (alias for `rocky topic <name>`).
    #[command(alias = "ls")]
    List {
        /// Topic name (substring match). When given, prints the matching topic
        /// as full-detail JSON — same output as `rocky topic <name>`.
        name: Option<String>,
        /// Filter by creation date: today, yesterday, week, month, or a number of days (e.g. 7)
        #[arg(long)]
        since: Option<String>,
        /// Filter by domain (case-insensitive exact match)
        #[arg(long)]
        domain: Option<String>,
        /// Filter by repository name (case-insensitive exact match)
        #[arg(long)]
        repo: Option<String>,
        /// Emit a JSON array (used by the rocky-checkpoint skill for dedup lookup)
        #[arg(long)]
        json: bool,
    },
    /// Show all stored context for a topic: description, source commits, contexts, question bank
    #[command(alias = "show")]
    Inspect {
        /// Topic name (partial match)
        topic: String,
    },
    /// List all edges in the PKG (implication graph)
    Edges {
        /// Show edge stats summary instead of full list
        #[arg(long)]
        stats: bool,
    },
    /// Show topics queued in this project (skipped during sessions, not yet in PKG)
    Queue,
    /// Show recent prompts logged in this project
    Logs,
    /// Print the current PromptIQ score + trend
    PromptIq {
        /// Show the most recent N prompts with scores + feedback.
        #[arg(long)]
        recent: Option<usize>,
        /// JSON output (for the dashboard tile + the rescore skill).
        #[arg(long)]
        json: bool,
    },
    /// Show active configuration
    Config,

    // ── Skill primitives (called by /rocky-* skills) ────────────────────────
    /// Look up a topic by name and print its full record as JSON.
    /// Used by the rocky-quiz skill. (Alias: `rocky list <name>`.)
    Topic {
        /// Topic name (substring match — must resolve to exactly one topic)
        name: String,
    },
    /// Add a topic to the PKG (low-level — invoked by the rocky-checkpoint skill).
    /// In the agent-driven workflow, the agent extracts topics from recent commits
    /// and calls this for each one. Bypasses any LLM call inside Rocky.
    AddTopic {
        /// Topic name (noun phrase, ≤8 words)
        #[arg(long)]
        name: String,
        /// One-sentence description of the topic
        #[arg(long)]
        description: String,
        /// Domain hint: Language, Database, Auth, API, Frontend, DevOps, Architecture,
        /// Performance, Security, Testing, Tooling, Data, Other
        #[arg(long, default_value = "Other")]
        domain: String,
        /// Kind: concept | pattern | implementation
        #[arg(long, default_value = "concept")]
        kind: String,
        /// Diff hunk or code fragment that grounds future quiz questions
        #[arg(long)]
        context: Option<String>,
        /// Commit SHA this topic was learned from
        #[arg(long)]
        commit: Option<String>,
        /// Initial recall score (0..1). Defaults to 0.7 (newly-introduced).
        #[arg(long, default_value = "0.7")]
        score: f64,
    },
    /// Add a semantic edge between two topics (used by the rocky-checkpoint
    /// and rocky-backfill skills to connect related topics in the implication
    /// graph). Idempotent on duplicate (source, target, kind).
    AddEdge {
        /// Source topic name (substring match — must resolve to exactly one topic)
        #[arg(long)]
        source: String,
        /// Target topic name (substring match — must resolve to exactly one topic)
        #[arg(long)]
        target: String,
        /// Kind: implies | depends_on | conflicts_with | part_of
        #[arg(long, default_value = "implies")]
        kind: String,
        /// One-sentence rationale for why this edge exists
        #[arg(long, default_value = "")]
        description: String,
        /// Edge strength 0..1. Defaults to 0.5.
        #[arg(long, default_value = "0.5")]
        strength: f64,
    },
    /// Append a single question to a topic's question_bank (used by the rocky-quiz
    /// skill so good questions persist across sessions for rotation).
    AddQuestion {
        /// Topic name (substring match — must resolve to exactly one topic)
        #[arg(long)]
        topic: String,
        /// The question
        #[arg(long)]
        question: String,
        /// Ideal answer (≤200 chars)
        #[arg(long)]
        answer: String,
        /// Short clue / hint shown when the user asks for one
        #[arg(long, default_value = "")]
        clue: String,
    },
    /// Hard-delete a topic from the PKG (used by the rocky-quiz skill's [x] action).
    DeleteTopic {
        /// Topic name (substring match — must resolve to exactly one topic)
        topic: String,
    },
    /// Reassign a topic's taxonomy domain. Used for cleanup passes; no LLM call.
    SetDomain {
        /// Topic name (exact match)
        topic: String,
        /// New domain — one of the 13 official: Language, Database, Auth, API,
        /// Frontend, DevOps, Architecture, Performance, Security, Testing, Tooling, Data, Other
        domain: String,
    },
    /// Record a quiz outcome for a topic. Used by the rocky-quiz skill.
    Review {
        /// Topic name (substring match) or topic id
        topic: String,
        /// Score in [0, 1] — 1.0 = perfect recall, 0.0 = total miss
        #[arg(long)]
        score: f64,
        /// The question that was asked
        #[arg(long)]
        question: Option<String>,
        /// The answer the user gave (recorded for audit)
        #[arg(long)]
        answer: Option<String>,
        /// Short feedback line shown to the user (recorded for audit)
        #[arg(long)]
        feedback: Option<String>,
    },
    /// List topics due for review as JSON. Used by the rocky-quiz skill.
    Due {
        /// Maximum number of topics to surface (lowest retrievability first)
        #[arg(long, default_value = "5")]
        limit: usize,
        /// Filter by domain (case-insensitive exact match)
        #[arg(long)]
        domain: Option<String>,
        /// Filter by repository name (case-insensitive exact match)
        #[arg(long)]
        repo: Option<String>,
    },
    /// Read or update the project context summary as JSON.
    /// Used by the /rocky-checkpoint and /rocky-backfill skills to ground topic
    /// extraction in the project's vocabulary without requiring standalone API keys.
    Context {
        /// Save a new architectural summary for this project (resets commits_since_explore = 0)
        #[arg(long)]
        set: Option<String>,
        /// Source files used to synthesize the summary (e.g. --source README.md --source AGENTS.md)
        #[arg(long = "source")]
        sources: Vec<String>,
    },
    /// Inspect / drain the post-commit queue. Used by the rocky-checkpoint skill.
    Checkpoint {
        #[command(subcommand)]
        action: CheckpointAction,
    },
    /// Log a prompt for PromptIQ scoring + the per-project quiz history.
    /// Generic primitive — call from any agent's hook, shell alias, IDE plugin.
    Prompt {
        /// Where the prompt came from (agy, claude, opencode, manual, ...)
        #[arg(long, default_value = "manual")]
        source: String,
        /// The prompt text. Reads from stdin if omitted.
        #[arg(long)]
        log: Option<String>,
    },
    /// Persist an agent-evaluated PromptIQ score for a logged prompt. Called
    /// by the /rocky-promptiq skill after the agent judges the prompt.
    PromptEval {
        /// Prompt id (returned by `rocky prompts --json`)
        #[arg(long)]
        id: i64,
        /// Score 0..100
        #[arg(long)]
        score: i64,
        /// Short human-readable feedback (≤512 chars)
        #[arg(long)]
        feedback: Option<String>,
    },
    /// Dump prompts as JSON. Used by the rescore skill.
    Prompts {
        /// Only prompts that haven't been agent-rescored yet.
        #[arg(long)]
        unscored: bool,
        /// Look back N days (default 7)
        #[arg(long, default_value = "7")]
        since_days: i64,
    },

    // ── Setup & sync ────────────────────────────────────────────────────────
    /// Install a hook (git post-commit by default)
    Install {
        #[command(subcommand)]
        target: Option<HookTarget>,
    },
    /// Remove a hook (git post-commit by default)
    Uninstall {
        #[command(subcommand)]
        target: Option<HookTarget>,
    },
    /// Commit PKG + pkg.json to git; optionally push or initialise the repo
    Sync {
        /// Initialise git repo and optionally set a remote URL
        #[arg(long, value_name = "REMOTE_URL")]
        init: Option<Option<String>>,
        /// Commit pending changes and push to configured remote
        #[arg(long)]
        push: bool,
        /// Show PKG git status
        #[arg(long)]
        status: bool,
    },
    /// Rebuild graph.db from pkg/pkg.json (use after cloning on a new machine)
    Restore,
    /// Export all PKG topics to your PKG directory (Obsidian-compatible markdown)
    Export,

    // ── Maintenance & batch ─────────────────────────────────────────────────
    /// Search for and delete topics from your PKG
    Delete {
        /// Search query (substring match on topic name and description)
        query: Option<String>,
        /// Delete topics added on or after this date (YYYY-MM-DD)
        #[arg(long, value_name = "YYYY-MM-DD")]
        since: Option<String>,
        /// Delete topics added on or before this date (YYYY-MM-DD)
        #[arg(long, value_name = "YYYY-MM-DD")]
        before: Option<String>,
    },
    /// Scan git history and add topics to your PKG without interactive Q&A
    Backfill {
        /// Include commits from all authors (default: current user only)
        #[arg(long)]
        all_authors: bool,
        /// Maximum number of commits to scan (default: all)
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        /// Retroactively generate missing clues for nodes that already have canonical Q&A
        #[arg(long)]
        fill_clues: bool,
        /// Retroactively generate question_bank for nodes that don't have one yet
        #[arg(long)]
        fill_question_bank: bool,
    },
    /// Assign taxonomy domains to existing undomained topics via LLM
    Classify,

    // ── Hooks (auto-invoked, you don't type these) ──────────────────────────
    /// Agent prompt hook — reads JSON or text from stdin, logs prompt (non-blocking)
    Hook {
        /// Optional source agent name (e.g. agy, claude, opencode). Auto-detected if omitted.
        #[arg(long)]
        source: Option<String>,
    },
    /// Silently queue the latest commit's diff for later batch processing.
    /// Intended for the git post-commit hook in agent-aware queue mode.
    /// No LLM call. The /rocky-checkpoint skill drains the queue at session end.
    PostCommit,
}

#[derive(Subcommand)]
pub enum HookTarget {
    /// Git post-commit hook — silently queues each commit for the `/rocky-checkpoint` skill (default)
    Git,
    /// Agent prompt hook — configures automatic prompt logging for supported coding agents
    Hook,
    /// Enable prompt logging for this project without the git hook
    Prompt,
    /// Install the Rocky skills across detected coding agents (AGY, Claude Code, OpenCode)
    /// and optionally into the current workspace (.agents/skills/).
    Skills {
        /// Also write skills to ./.agents/skills/ in the current repository
        #[arg(long)]
        workspace: bool,
        /// Force writing to ~/.config/opencode/skills/ even if not yet created
        #[arg(long)]
        opencode: bool,
    },
    /// Full universal agent integration: prompt logging + queue-mode git hook + skills
    /// across all detected agents (AGY, Claude Code, OpenCode, plus optional workspace .agents/skills/).
    All {
        /// Also write skills to ./.agents/skills/ in the current repository
        #[arg(long)]
        workspace: bool,
    },
}

#[derive(Subcommand)]
pub enum CheckpointAction {
    /// Print the queued commits + their diffs as JSON. Read-only.
    Diff,
    /// Drain the queue for this project (call after extraction succeeds).
    Mark {
        /// Only drain queued commits up to and including this queue row ID
        #[arg(long)]
        up_to_id: Option<i64>,
    },
    /// Print recent commits + diffs as JSON for agent-driven backfill.
    /// Read-only — does not interact with the post-commit queue.
    History {
        /// Maximum number of commits to emit (newest first).
        #[arg(long, default_value = "50")]
        limit: usize,
        /// Include commits from all authors (default: current git user only).
        #[arg(long)]
        all_authors: bool,
    },
}

// ── entry point ───────────────────────────────────────────────────────────────

