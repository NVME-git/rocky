mod config;
mod db;
mod fsrs;
mod local_log;
mod node;
mod obsidian;
pub mod personality;
mod promptiq;
mod server;
mod session;
mod sync;
mod teacher;
mod voice;

use std::io::{self, Read as _, Write as _};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use colored::Colorize;

use config::Config;
use db::Db;
use node::Kind;
use session::Session;
use teacher::{Difficulty, Teacher, TopicInfo};

const MAX_QUESTIONS: u32 = 3;

// ── CLI definition ────────────────────────────────────────────────────────────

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

Run `rocky <command> --help` for details on any command.\n",
)]
struct Cli {
    /// Task description to analyze before starting work
    task: Option<String>,

    /// After-mode: review topics from a completed task or commit message
    #[arg(long, value_name = "MSG")]
    after: Option<String>,

    #[command(subcommand)]
    subcommand: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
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
enum HookTarget {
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
enum CheckpointAction {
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

fn main() {
    if let Err(e) = run() {
        eprintln!("{} {e:#}", "error:".truecolor(226, 75, 74).bold());
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    dotenvy::dotenv().ok();

    let cli = Cli::parse();

    // Hook subcommand runs before config/db setup — must be non-blocking
    if let Some(Cmd::Hook { ref source }) = cli.subcommand {
        return run_hook(source.as_deref());
    }

    let cfg = Config::load()?;
    let db = Db::open(&cfg.db_path, &cfg.pkg_dir)?;
    let p = personality::Personality::new(cfg.personality);

    match cli.subcommand {
        Some(Cmd::Install { target }) => {
            match target.unwrap_or(HookTarget::Git) {
                HookTarget::Git => {
                    let (ok, msg) = install_git_hook()?;
                    if ok {
                        p.banner();
                        println!("  {} {msg}", "✓".truecolor(29, 158, 117));
                        println!();
                        println!("  {}", "Rocky will queue each commit in this repo for /rocky-checkpoint.".dimmed());
                        println!("  {}", "Use  rocky quiz  or  /rocky-quiz  for an on-demand session anytime.".dimmed());
                    } else {
                        println!("  {} {msg}", "✗".truecolor(226, 75, 74));
                    }
                }
                HookTarget::Hook => {
                    let (ok, msg) = install_agent_hook()?;
                    if ok {
                        p.banner();
                        println!("  {} {msg}", "✓".truecolor(29, 158, 117));
                        println!();
                        println!("  {}", "Rocky will silently log agent prompts in enabled projects.".dimmed());
                        println!("  {}", "Run  rocky install prompt  in each project to enable logging there.".dimmed());
                        println!("  {}", "Run  /rocky-review  at the end of a session to checkpoint & score prompts.".dimmed());
                    } else {
                        println!("  {} {msg}", "✗".truecolor(226, 75, 74));
                    }
                }
                HookTarget::Prompt => {
                    let (ok, msg) = local_log::install_prompt_marker()?;
                    if ok {
                        println!("  {} {msg}", "✓".truecolor(29, 158, 117));
                        println!("  {}", "Prompt logging enabled for this project.".dimmed());
                        println!("  {}", "Run  /rocky-review  or  rocky quiz  after a coding session.".dimmed());
                    } else {
                        println!("  {} {msg}", "✗".truecolor(226, 75, 74));
                    }
                }
                HookTarget::Skills { workspace, opencode } => {
                    p.banner();
                    for (ok, msg) in install_universal_skills(workspace, opencode)? {
                        let glyph = if ok { "✓".truecolor(29, 158, 117) } else { "·".dimmed() };
                        println!("  {glyph} {msg}");
                    }
                    println!();
                    println!("  {}", "In your coding agent (AGY, Claude Code, OpenCode), type  /rocky-review  at session end.".dimmed());
                    println!("  {}", "For CI / automation, call  /rocky-checkpoint  or  /rocky-promptiq  directly.".dimmed());
                    println!("  {}", "Type  /rocky-quiz  any time to drill your weakest topics.".dimmed());
                }
                HookTarget::All { workspace } => {
                    p.banner();
                    println!("  {}", "Installing universal agent integration (skill-driven default):".dimmed());

                    let (ok1, msg1) = install_agent_hook()?;
                    println!("    {} {msg1}", if ok1 { "✓".truecolor(29, 158, 117) } else { "·".dimmed() });

                    let (ok3, msg3) = install_git_hook()?;
                    println!("    {} {msg3}", if ok3 { "✓".truecolor(29, 158, 117) } else { "·".dimmed() });

                    let (ok4, msg4) = local_log::install_prompt_marker()?;
                    println!("    {} {msg4}", if ok4 { "✓".truecolor(29, 158, 117) } else { "·".dimmed() });

                    for (ok, msg) in install_universal_skills(workspace, false)? {
                        println!("    {} {msg}", if ok { "✓".truecolor(29, 158, 117) } else { "·".dimmed() });
                    }

                    println!();
                    println!("  {}", "In your coding agent (AGY, Claude Code, OpenCode):".dimmed());
                    println!("  {}", "  · Type  /rocky-review  at the end of a session (extracts topics + scores prompts).".dimmed());
                    println!("  {}", "  · Type  /rocky-quiz    any time to drill your weakest topics.".dimmed());
                    println!("  {}", "  · Run   rocky view     to open the interactive PKG dashboard in your browser.".dimmed());
                }
            }
        }
        Some(Cmd::Uninstall { target }) => {
            match target.unwrap_or(HookTarget::Git) {
                HookTarget::Git => {
                    let (ok, msg) = uninstall_git_hook()?;
                    if ok {
                        println!("  {} {msg}", "✓".truecolor(29, 158, 117));
                    } else {
                        println!("  {} {msg}", "✗".truecolor(226, 75, 74));
                    }
                }
                HookTarget::Hook => {
                    let (ok, msg) = uninstall_agent_hook()?;
                    if ok {
                        println!("  {} {msg}", "✓".truecolor(29, 158, 117));
                    } else {
                        println!("  {} {msg}", "✗".truecolor(226, 75, 74));
                    }
                }
                HookTarget::Prompt => {
                    let (ok, msg) = local_log::uninstall_prompt_marker()?;
                    if ok {
                        println!("  {} {msg}", "✓".truecolor(29, 158, 117));
                    } else {
                        println!("  {} {msg}", "✗".truecolor(226, 75, 74));
                    }
                }
                HookTarget::Skills { workspace, opencode } => {
                    for (ok, msg) in uninstall_universal_skills(workspace, opencode)? {
                        let glyph = if ok { "✓".truecolor(29, 158, 117) } else { "·".dimmed() };
                        println!("  {glyph} {msg}");
                    }
                }
                HookTarget::All { workspace } => {
                    let _ = uninstall_agent_hook()?;
                    let _ = uninstall_git_hook()?;
                    let _ = local_log::uninstall_prompt_marker()?;
                    let _ = uninstall_universal_skills(workspace, true)?;
                    println!("  {} Universal agent integration removed.", "✓".truecolor(29, 158, 117));
                }
            }
        }
        Some(Cmd::Config) => cfg.show(),
        Some(Cmd::Quiz { topic, hours, voice }) => {
            let teacher = make_teacher(&cfg)?;
            let cli_voice: Option<voice::CliVoice> = if voice {
                match voice::make_stt(&cfg)? {
                    Some(stt) => {
                        if !voice::recorder_available() {
                            eprintln!(
                                "  {} No recorder found — install arecord (Linux: sudo apt install alsa-utils) \
                                 or rec (macOS: brew install sox).",
                                "!".truecolor(239, 159, 39)
                            );
                            None
                        } else {
                            Some(voice::CliVoice::new(stt))
                        }
                    }
                    None => {
                        eprintln!(
                            "  {} Voice is off — set [voice] provider = \"whisper-cpp\" in ~/.config/rocky/config.toml.",
                            "!".truecolor(239, 159, 39)
                        );
                        None
                    }
                }
            } else {
                None
            };
            let session = Session::new(
                Db::open(&cfg.db_path, &cfg.pkg_dir)?,
                cfg.daily_budget,
                cfg.min_gap_minutes,
            );
            if let Some(query) = topic {
                run_quiz_topic(&db, &teacher, &session, &p, &query, &cfg.edge_reuse, cli_voice.as_ref())?;
            } else {
                run_quiz(&db, &teacher, &session, &p, hours, &cfg.edge_reuse, cli_voice.as_ref())?;
            }
            auto_sync(&db, &cfg);
        }
        Some(Cmd::Dedupe { dry_run, auto }) => {
            let teacher = make_teacher(&cfg)?;
            run_dedupe(&db, &teacher, dry_run, auto)?;
        }
        Some(Cmd::Inspect { topic }) => inspect_topic(&db, &topic)?,
        Some(Cmd::Stats) => show_stats(&db, &cfg, &p)?,
        Some(Cmd::List { name, since, domain, repo, json }) => {
            // `rocky list <name>` is the human-friendly alias for `rocky topic <name>`:
            // both emit the single-topic full-detail JSON the rocky-quiz skill consumes.
            if let Some(n) = name {
                emit_topic_json(&db, &n)?;
            } else if json {
                emit_topics_json(&db, since.as_deref(), domain.as_deref(), repo.as_deref())?;
            } else {
                list_topics(&db, since.as_deref(), domain.as_deref(), repo.as_deref())?;
            }
        }
        Some(Cmd::AddTopic { name, description, domain, kind, context, commit, score }) => {
            run_add_topic(&db, &name, &description, &domain, &kind, context.as_deref(), commit.as_deref(), score)?;
        }
        Some(Cmd::AddEdge { source, target, kind, description, strength }) => {
            run_add_edge(&db, &source, &target, &kind, &description, strength)?;
        }
        Some(Cmd::Context { set, sources }) => {
            if let Some(summary) = set {
                set_project_context_json(&db, &summary, &sources)?;
            } else {
                emit_project_context_json(&db)?;
            }
        }
        Some(Cmd::Checkpoint { action }) => match action {
            CheckpointAction::Diff => emit_checkpoint_diff_json(&db)?,
            CheckpointAction::Mark { up_to_id } => run_checkpoint_mark(&db, up_to_id)?,
            CheckpointAction::History { limit, all_authors } => {
                emit_checkpoint_history_json(limit, all_authors)?
            }
        },
        Some(Cmd::Due { limit, domain, repo }) => {
            emit_due_json(&db, limit, domain.as_deref(), repo.as_deref())?;
        }
        Some(Cmd::Topic { name }) => emit_topic_json(&db, &name)?,
        Some(Cmd::AddQuestion { topic, question, answer, clue }) => {
            run_add_question(&db, &topic, &question, &answer, &clue)?;
        }
        Some(Cmd::DeleteTopic { topic }) => {
            run_delete_topic(&db, &topic)?;
        }
        Some(Cmd::SetDomain { topic, domain }) => {
            let node_id = Db::node_id_static(&topic);
            if db.get_node(&topic)?.is_none() {
                eprintln!("topic not found: {topic}");
                std::process::exit(2);
            }
            db.set_domain(&node_id, &domain)?;
            println!("{}", serde_json::json!({ "topic": topic, "domain": domain, "ok": true }));
        }
        Some(Cmd::Review { topic, score, question, answer, feedback }) => {
            run_record_review(&db, &topic, score, question.as_deref(), answer.as_deref(), feedback.as_deref())?;
        }
        Some(Cmd::Delete { query, since, before }) => {
            delete_topics(&db, &cfg.pkg_dir, query.as_deref(), since.as_deref(), before.as_deref())?;
        }
        Some(Cmd::Export) => run_export(&db, &cfg)?,
        Some(Cmd::Queue) => run_queue()?,
        Some(Cmd::Logs) => run_logs()?,
        Some(Cmd::Diff { git_ref, staged }) => {
            let teacher = make_teacher(&cfg)?;
            let session = Session::new(
                Db::open(&cfg.db_path, &cfg.pkg_dir)?,
                cfg.daily_budget,
                cfg.min_gap_minutes,
            );
            run_diff(&db, &teacher, &session, &p, git_ref.as_deref(), staged, &cfg.edge_reuse, &cfg)?;
            auto_sync(&db, &cfg);
        }
        Some(Cmd::Hook { .. }) => unreachable!(),
        Some(Cmd::Sync { init, push, status }) => {
            run_sync(&db, &cfg, init, push, status)?;
        }
        Some(Cmd::Restore) => {
            let pkg_json = cfg.pkg_dir.join("pkg.json");
            let count = db.import_pkg_json(&pkg_json)?;
            println!("  {} Restored {count} topics from {}", "✓".truecolor(29, 158, 117), pkg_json.display());
            println!("  {}", "Run  rocky export  to sync PKG files.".dimmed());
        }
        Some(Cmd::Classify) => {
            run_classify(&db, &make_teacher(&cfg)?)?;
        }
        Some(Cmd::Edges { stats }) => {
            show_edges(&db, stats)?;
        }
        Some(Cmd::View) => {
            server::run(&db, &cfg)?;
        }
        Some(Cmd::Feedback) => {
            run_feedback()?;
        }
        Some(Cmd::Backfill { all_authors, limit, fill_clues, fill_question_bank }) => {
            run_backfill(&db, &make_teacher(&cfg)?, &cfg, all_authors, limit, fill_clues, fill_question_bank)?;
        }
        Some(Cmd::Explore { force, quiet, show }) => {
            if show {
                show_project_context(&db)?;
            } else {
                run_explore(&db, &make_teacher(&cfg)?, force, quiet)?;
            }
        }
        Some(Cmd::PostCommit) => {
            run_post_commit(&db)?;
        }
        Some(Cmd::Prompt { source, log }) => {
            let text = match log {
                Some(t) => t,
                None => {
                    let mut s = String::new();
                    io::stdin().read_to_string(&mut s)?;
                    s
                }
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(());
            }
            let project = std::env::current_dir().ok().and_then(|p| p.to_str().map(String::from)).unwrap_or_default();
            let id = promptiq::log_prompt(trimmed, &source, &project)?;
            // Optionally print immediate feedback (config-gated).
            if cfg.promptiq.feedback == "immediate" {
                if let Some(score) = promptiq::heuristic_score(trimmed) {
                    let critique = promptiq::heuristic_top_issue(trimmed, &score);
                    eprintln!("[PromptIQ {}] {}{}",
                        score.total,
                        if critique.is_empty() { "" } else { "· " },
                        critique);
                }
            }
            // Print id so callers can chain (e.g. shell aliases that rescore).
            println!("{}", serde_json::json!({ "id": id, "source": source }));
        }
        Some(Cmd::PromptIq { recent, json }) => {
            promptiq::ensure_migrated(&db)?;
            let report = promptiq::current_iq()?;
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else {
                promptiq::print_iq_human(&report);
                if let Some(n) = recent {
                    promptiq::print_recent_human(n)?;
                }
            }
        }
        Some(Cmd::PromptEval { id, score, feedback }) => {
            promptiq::set_llm_score(id, score, feedback.as_deref())?;
            println!("{}", serde_json::json!({ "id": id, "llm_score": score, "ok": true }));
        }
        Some(Cmd::Prompts { unscored, since_days }) => {
            promptiq::ensure_migrated(&db)?;
            let prompts = promptiq::list_prompts(unscored, since_days)?;
            println!("{}", serde_json::to_string(&prompts)?);
        }
        None => {
            if let Some(msg) = cli.after {
                let teacher = make_teacher(&cfg)?;
                let session = Session::new(
                    Db::open(&cfg.db_path, &cfg.pkg_dir)?,
                    cfg.daily_budget,
                    cfg.min_gap_minutes,
                );
                run_task(&db, &teacher, &session, &p, &msg, "after", &cfg.edge_reuse)?;
                auto_sync(&db, &cfg);
            } else if let Some(task) = cli.task {
                let teacher = make_teacher(&cfg)?;
                let session = Session::new(
                    Db::open(&cfg.db_path, &cfg.pkg_dir)?,
                    cfg.daily_budget,
                    cfg.min_gap_minutes,
                );
                run_task(&db, &teacher, &session, &p, &task, "manual", &cfg.edge_reuse)?;
                auto_sync(&db, &cfg);
            } else {
                use clap::CommandFactory;
                Cli::command().print_help()?;
                println!();
            }
        }
    }

    Ok(())
}

fn make_teacher(cfg: &Config) -> Result<Teacher> {
    if cfg.privacy_strict && cfg.llm_provider != "ollama" {
        anyhow::bail!(
            "privacy.strict = true forbids non-local LLM providers, but provider = \"{}\".\n  \
             Either switch to Ollama in your config, or disable privacy.strict.",
            cfg.llm_provider
        );
    }
    if cfg.llm_provider == "ollama" {
        Ok(Teacher::ollama(cfg.ollama_base_url.clone(), cfg.llm_model.clone()))
    } else {
        let key = std::env::var("ANTHROPIC_API_KEY")
            .context("ANTHROPIC_API_KEY not set — add it to .env or your environment")?;
        Ok(Teacher::claude(key, cfg.llm_model.clone()))
    }
}

// ── commands ──────────────────────────────────────────────────────────────────

fn show_stats(db: &Db, cfg: &Config, p: &personality::Personality) -> Result<()> {
    print_header();
    let (total, known, stale, gaps) = db.summary()?;
    println!("\n  Total topics:  {total}");
    println!("  {}", format!("Known:         {known}").truecolor(29, 158, 117));
    println!("  {}", format!("Fading:        {stale}").truecolor(239, 159, 39));
    println!("  {}", format!("Gaps/weak:     {gaps}").truecolor(226, 75, 74));

    // Surface the single weakest topic so the user has an obvious next action.
    let mut weakest: Option<(f64, String)> = None;
    for n in db.all_nodes()?.iter().filter(|n| !n.kind.is_domain()) {
        let (_, _, recall) = db.node_recall(n);
        match weakest {
            None => weakest = Some((recall, n.topic.clone())),
            Some((cur, _)) if recall < cur => weakest = Some((recall, n.topic.clone())),
            _ => {}
        }
    }
    if let Some((recall, topic)) = weakest {
        println!(
            "  {}",
            format!("Weakest:       {topic}  (recall {:.0}%)", recall * 100.0).dimmed()
        );
    }

    nudge_if_context_stale(db);

    let session = Session::new(
        Db::open(&cfg.db_path, &cfg.pkg_dir)?,
        cfg.daily_budget,
        cfg.min_gap_minutes,
    );
    let budget = session.budget_remaining()?;
    let (allowed, reason) = session.can_quiz()?;
    if !allowed {
        println!("\n  {}", reason.dimmed());
    } else {
        println!(
            "\n  {}",
            format!(
                "Quiz budget: {budget}/{} remaining today  ·  provider: {} ({})",
                cfg.daily_budget, cfg.llm_provider, cfg.llm_model
            )
            .dimmed()
        );
    }
    let (edge_total, most_connected, most_count, _) = db.edge_stats()?;
    if edge_total > 0 {
        println!(
            "  {}",
            format!(
                "Edges: {edge_total} total  ·  Most connected: {most_connected} ({most_count} edges)"
            )
            .dimmed()
        );
    }

    if let Some(mood) = p.pkg_mood(known, total) {
        println!("\n  {mood}");
    }
    println!();
    Ok(())
}

fn parse_since_days(since: &str) -> Option<i64> {
    match since.trim().to_lowercase().as_str() {
        "today"     => Some(0),
        "yesterday" => Some(1),
        "week"      => Some(7),
        "month"     => Some(30),
        other => other.strip_suffix('d').unwrap_or(other).parse::<i64>().ok(),
    }
}

fn matches_domain_and_repo(n: &node::Node, domain: Option<&str>, repo: Option<&str>) -> bool {
    if let Some(d) = domain {
        if !n.domain.eq_ignore_ascii_case(d.trim()) {
            return false;
        }
    }
    if let Some(r) = repo {
        let target = r.trim();
        let in_repos = n.repos.iter().any(|x| x.eq_ignore_ascii_case(target));
        let in_repo = n.repo.eq_ignore_ascii_case(target);
        if !in_repos && !in_repo {
            return false;
        }
    }
    true
}

fn list_topics(
    db: &Db,
    since: Option<&str>,
    domain: Option<&str>,
    repo: Option<&str>,
) -> Result<()> {
    print_header();
    let cutoff: Option<chrono::NaiveDate> = since.and_then(parse_since_days).map(|days| {
        chrono::Local::now().date_naive() - chrono::Duration::days(days)
    });

    let nodes: Vec<_> = db.all_nodes()?
        .into_iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| cutoff.is_none_or(|c| n.created_at >= c))
        .filter(|n| matches_domain_and_repo(n, domain, repo))
        .collect();

    if nodes.is_empty() {
        if let Some(s) = since {
            println!("\n  No topics added matching --since {s}.");
        } else {
            println!("\n  PKG is empty. Run a task to populate it.");
        }
        return Ok(());
    }

    println!(
        "\n  {:<35} {:<14} {:<14} {:<14} {:<7} {:<7} {:<7} Last Reviewed",
        "Topic", "Domain", "Kind", "Recall", "Stab", "Diff", "Reviews"
    );
    println!("  {}", "─".repeat(115).dimmed());

    // Sort by recall_now descending (most-recalled at top, gaps at bottom).
    let mut scored: Vec<_> = nodes
        .into_iter()
        .map(|n| {
            let (_, _, recall) = db.node_recall(&n);
            (recall, n)
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    for (recall, node) in scored {
        let cls = fsrs::classify(recall);
        let filled = (recall * 10.0) as usize;
        let bar = format!("{}{}", "█".repeat(filled), "░".repeat(10 - filled));
        let topic_str = safe_prefix(&node.topic, 34);
        let domain_str = if node.domain.is_empty() { "—" } else { &node.domain };
        let domain_str = safe_prefix(domain_str, 13);
        let stab_str = format!("{:.1}d", node.stability);
        let diff_str = format!("{:.2}", node.difficulty);
        let line = format!(
            "  {:<35} {:<14} {:<14} {} {:.0}%  {:<7} {:<7} {:<7} {}",
            topic_str,
            domain_str,
            node.kind.as_str(),
            bar,
            recall * 100.0,
            stab_str,
            diff_str,
            node.review_count,
            node.last_reviewed
        );
        let colored = match cls {
            "known" => line.truecolor(29, 158, 117).to_string(),
            "stale" => line.truecolor(239, 159, 39).to_string(),
            _ => line.truecolor(226, 75, 74).to_string(),
        };
        println!("{colored}");
    }

    println!(
        "\n  {}",
        "Stab = days until recall hits 90%  ·  Diff = topic difficulty for you (0=easy, 1=hard)  ·  Reviews = times quizzed".dimmed()
    );
    println!();
    Ok(())
}

fn inspect_topic(db: &Db, query: &str) -> Result<()> {
    let nodes = db.all_nodes()?;
    let q = query.to_lowercase();
    let matches: Vec<_> = nodes.iter().filter(|n| n.topic.to_lowercase().contains(&q)).collect();

    if matches.is_empty() {
        println!("\n  No topic matching '{query}'.");
        return Ok(());
    }
    if matches.len() > 1 {
        println!("\n  Multiple matches — be more specific:");
        for n in &matches {
            println!("    · {}", n.topic);
        }
        return Ok(());
    }

    let n = matches[0];
    let div = "─".repeat(60);

    println!("\n  {}", div.dimmed());
    println!("  {} {}", "◆".truecolor(29, 158, 117), n.topic.bold());
    println!("  {}", div.dimmed());

    println!("\n  {:<18} {}", "Kind:".dimmed(), n.kind.as_str());
    println!("  {:<18} {}", "Domain:".dimmed(), if n.domain.is_empty() { "—" } else { &n.domain });
    println!("  {:<18} {}", "Created:".dimmed(), n.created_at);
    println!("  {:<18} {}", "Last reviewed:".dimmed(), n.last_reviewed);
    println!("  {:<18} {}", "Reviews:".dimmed(), n.review_count);
    println!("  {:<18} {:.2}", "Difficulty:".dimmed(), n.difficulty);
    println!("  {:<18} {:.1}d", "Stability:".dimmed(), n.stability);
    println!("  {:<18} {}", "Encounters:".dimmed(), n.encounter_count);

    println!("\n  {}", "Description:".dimmed());
    println!("  {}", n.description);

    if !n.source_commits.is_empty() {
        println!("\n  {}", "Source commits:".dimmed());
        for sha in &n.source_commits {
            println!("    · {}", sha);
        }
    }

    if !n.contexts.is_empty() {
        println!("\n  {}", "Creation contexts:".dimmed());
        for ctx in &n.contexts {
            println!("    · {}", ctx);
        }
    }

    if !n.canonical_question.is_empty() {
        println!("\n  {}", "Canonical Q&A:".dimmed());
        println!("  Q: {}", n.canonical_question);
        println!("  A: {}", n.canonical_answer);
        if !n.canonical_clue.is_empty() {
            println!("  Clue: {}", n.canonical_clue.dimmed());
        }
    }

    if !n.question_bank.is_empty() {
        println!("\n  {} ({} questions)", "Question bank:".dimmed(), n.question_bank.len());
        for (i, q) in n.question_bank.iter().enumerate() {
            println!("\n  {}. {} {}", i + 1, q.question, format!("[asked {}×]", q.asked_count).dimmed());
            println!("     A: {}", q.answer);
            println!("     Clue: {}", q.clue.dimmed());
        }
    }

    println!("\n  {}", div.dimmed());
    println!();
    Ok(())
}

// Smaller diff limit for backfill — keeps LLM requests fast and avoids timeouts
const MAX_BACKFILL_DIFF_CHARS: usize = 6_000;
// Pause between commits to avoid overwhelming a local Ollama instance
const BACKFILL_COMMIT_DELAY_MS: u64 = 1_000;
// Pause between edge-generation calls after all nodes are added
const BACKFILL_EDGE_DELAY_MS: u64 = 800;

fn run_backfill(db: &Db, teacher: &Teacher, cfg: &Config, all_authors: bool, limit: Option<usize>, fill_clues: bool, fill_question_bank: bool) -> Result<()> {
    use std::process::Command;

    // ── Fill-question-bank mode: retroactively generate question banks ─────────
    if fill_question_bank {
        let missing = db.nodes_missing_question_bank()?;
        if missing.is_empty() {
            println!("  {} All nodes already have a question bank.", "✓".truecolor(29, 158, 117));
            return Ok(());
        }

        // Try to ground bank generation in the project context for the current dir.
        let project_path = std::env::current_dir()
            .ok()
            .and_then(|p| p.canonicalize().ok())
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let project_summary = if project_path.is_empty() {
            String::new()
        } else {
            db.get_project_context(&project_path)
                .ok()
                .flatten()
                .map(|c| c.summary)
                .unwrap_or_default()
        };

        println!("  Generating question banks for {} node(s)...\n", missing.len());
        let mut filled = 0usize;
        for node in &missing {
            print!("    {} {}... ", "·".dimmed(), node.topic);
            io::stdout().flush()?;
            // Synthesise a "diff excerpt" from any creation contexts we have on
            // record. Better than nothing for legacy nodes; richer for nodes
            // created via session-end (which stored a real commit message).
            let diff_excerpt = node.contexts.join("\n");
            match teacher.generate_question_bank(
                &node.topic,
                &node.description,
                &project_summary,
                "",            // no transcript context for backfill
                &diff_excerpt,
            ) {
                Ok(bank) if !bank.is_empty() => {
                    db.set_question_bank(&node.topic, &bank).ok();
                    filled += 1;
                    println!("{}", format!("done ({} qs)", bank.len()).truecolor(29, 158, 117));
                }
                Ok(_) => println!("{}", "empty".truecolor(239, 159, 39)),
                Err(e) => println!("{}", format!("failed ({e})").truecolor(231, 130, 132)),
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        println!("\n  {} {}/{} question banks generated.",
            "✓".truecolor(29, 158, 117), filled, missing.len());
        return Ok(());
    }

    // ── Fill-clues mode: retroactively generate clues for existing canonical nodes ──
    if fill_clues {
        let missing = db.nodes_missing_clue()?;
        if missing.is_empty() {
            println!("  {} All canonical nodes already have clues.", "✓".truecolor(29, 158, 117));
            return Ok(());
        }
        println!("  Generating clues for {} node(s)...\n", missing.len());
        let mut filled = 0usize;
        for node in &missing {
            print!("    {} {}... ", "·".dimmed(), node.topic);
            io::stdout().flush()?;
            match teacher.generate_clue(&node.topic, &node.description, &node.canonical_question) {
                Ok(clue) => {
                    db.set_canonical_qa(&node.topic, &node.canonical_question, &node.canonical_answer, &clue).ok();
                    filled += 1;
                    println!("{}", "done".truecolor(29, 158, 117));
                }
                Err(e) => println!("{}", format!("failed ({e})").truecolor(231, 130, 132)),
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        println!("\n  {} {}/{} clues generated.", "✓".truecolor(29, 158, 117), filled, missing.len());
        return Ok(());
    }

    print_header();

    // ── Seed taxonomy skeleton ────────────────────────────────────────────────
    db.ensure_taxonomy_skeleton()
        .context("Failed to seed taxonomy skeleton")?;
    println!("\n  {}", "Taxonomy skeleton ready.".dimmed());

    // ── Resolve author filter ─────────────────────────────────────────────────
    let author_email = if all_authors {
        None
    } else {
        let out = Command::new("git").args(["config", "user.email"]).output()?;
        let email = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if email.is_empty() {
            eprintln!("  {} Could not read git user.email — use --all-authors to skip filtering.", "!".truecolor(239, 159, 39));
            return Ok(());
        }
        Some(email)
    };

    // ── Get commit SHAs (oldest first) ────────────────────────────────────────
    let mut log_args = vec!["log", "--pretty=format:%H", "--reverse"];
    let author_arg;
    if let Some(ref email) = author_email {
        author_arg = format!("--author={email}");
        log_args.push(&author_arg);
    }
    let log_out = Command::new("git").args(&log_args).output()
        .context("Failed to run git log — are you in a git repository?")?;
    let all_shas: Vec<String> = String::from_utf8_lossy(&log_out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    if all_shas.is_empty() {
        let scope = author_email.as_deref().unwrap_or("all authors");
        println!("  No commits found for {scope}.");
        return Ok(());
    }

    let shas: Vec<String> = match limit {
        Some(n) => all_shas.into_iter().rev().take(n).collect::<Vec<_>>().into_iter().rev().collect(),
        None => all_shas,
    };

    let scope_desc = match (&author_email, limit) {
        (Some(e), Some(n)) => format!("last {n} commits by {e}"),
        (Some(e), None) => format!("all commits by {e}"),
        (None, Some(n)) => format!("last {n} commits"),
        (None, None) => "all commits".to_string(),
    };

    println!("  Scanning {scope_desc} ({} commits)…\n", shas.len());

    // Snapshot existing node IDs (excluding skeleton) so we know what's truly new.
    // Updated as nodes are added so later commits don't re-process the same topic.
    let mut existing_ids: std::collections::HashSet<String> = db
        .all_nodes()?
        .into_iter()
        .filter(|n| !n.kind.is_domain())
        .map(|n| Db::node_id_static(&n.topic))
        .collect();

    let repo = detect_repo_name();
    let project_summary = load_or_create_project_summary(&cfg.rocky_dir, &repo, teacher);
    if !project_summary.is_empty() {
        println!("  {}", format!("Project: {project_summary}").dimmed());
    }

    let mut added = 0usize;
    let mut skipped = 0usize;

    // ── Process commits ───────────────────────────────────────────────────────
    for (i, sha) in shas.iter().enumerate() {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(BACKFILL_COMMIT_DELAY_MS));
        }

        let short = safe_prefix(sha, 7);
        let cdate = commit_date(sha);

        let msg_out = Command::new("git")
            .args(["log", "-1", "--pretty=%B", sha])
            .output()?;
        let commit_msg = String::from_utf8_lossy(&msg_out.stdout).trim().to_string();
        let commit_label = commit_msg.lines().next().unwrap_or(short).to_string();

        let raw_diff = {
            let diff_out = Command::new("git")
                .args(["diff", &format!("{sha}^"), sha, "--"])
                .output()?;
            if diff_out.status.success() {
                String::from_utf8_lossy(&diff_out.stdout).to_string()
            } else {
                let show_out = Command::new("git")
                    .args(["show", "--format=", sha])
                    .output()?;
                String::from_utf8_lossy(&show_out.stdout).to_string()
            }
        };

        if raw_diff.trim().is_empty() {
            continue;
        }

        let diff = truncate_to(raw_diff.trim(), MAX_BACKFILL_DIFF_CHARS);

        print!("  [{}/{}] {short} {}", i + 1, shas.len(), commit_label.dimmed());
        let _ = std::io::Write::flush(&mut std::io::stdout());

        let topics = match teacher.extract_topics_from_diff(&commit_msg, &diff) {
            Ok(t) => t,
            Err(_) => {
                std::thread::sleep(std::time::Duration::from_secs(2));
                match teacher.extract_topics_from_diff(&commit_msg, &diff) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!(" — failed: {e}");
                        continue;
                    }
                }
            }
        };

        let new_topics: Vec<_> = topics
            .iter()
            .filter(|t| !existing_ids.contains(&Db::node_id_static(&t.topic)))
            .collect();

        if new_topics.is_empty() {
            println!(" {}", "— no new topics".dimmed());
            skipped += topics.len();
            continue;
        }

        println!(" — {} new", new_topics.len());

        // Insert nodes with commit date and repo tag
        let mut commit_new: Vec<(String, String)> = Vec::new();
        for t in &new_topics {
            db.add_or_update(
                &t.topic,
                0.5,
                &Kind::from_str(&t.kind),
                &t.domain,
                &t.description,
                &commit_label,
                cdate,
                &repo,
                cdate,
            )?;
            // Mark as seen so later commits in this run don't re-process the same topic
            existing_ids.insert(Db::node_id_static(&t.topic));
            println!("    {} {}", "+".truecolor(29, 158, 117), t.topic);

            // Pre-generate question + ideal answer + clue from diff context (silent on failure)
            if let Ok((q, a, clue)) = teacher.generate_question_and_answer(
                &t.topic, &t.description, &commit_msg, &diff, &project_summary,
            ) {
                db.set_canonical_qa(&t.topic, &q, &a, &clue).ok();
            }

            commit_new.push((t.topic.clone(), t.description.clone()));
            added += 1;
        }
        skipped += topics.len() - new_topics.len();

        println!("    {} linking…", "◈".truecolor(6, 182, 212));
        generate_edges_for_new_nodes(db, teacher, &commit_new, BACKFILL_EDGE_DELAY_MS);
    }

    println!();
    println!(
        "  {} Added {} new topic{} · {} already in PKG",
        "✓".truecolor(29, 158, 117),
        added,
        if added == 1 { "" } else { "s" },
        skipped
    );
    if added > 0 {
        println!("  {}", "Run  rocky quiz  to start reviewing them.".dimmed());
    }

    Ok(())
}

fn truncate_to(s: &str, max_chars: usize) -> String {
    // `&s[..N]` is a BYTE slice; if N falls inside a multi-byte UTF-8 char it
    // panics. Use char_indices to find the nearest char boundary, then slice.
    let cut = match s.char_indices().nth(max_chars) {
        Some((byte_pos, _)) => byte_pos,
        None => return s.to_string(),  // fewer chars than max — return whole
    };
    let truncated = &s[..cut];
    let end = truncated.rfind('\n').unwrap_or(cut);
    format!("{}\n\n[... truncated ...]", &s[..end])
}


/// Called after all user-facing Q&A is done — generates implication edges silently.
/// Errors are logged as warnings; they never surface to the user or abort anything.
fn generate_edges_for_new_nodes(db: &Db, teacher: &Teacher, new_topics: &[(String, String)], delay_ms: u64) {
    use db::{Edge, EdgeKind};

    let existing = match db.all_nodes() {
        Ok(nodes) => nodes,
        Err(_) => return,
    };

    // Build the existing-node list: exclude newly added topics and domain skeleton nodes —
    // domain edges are created deterministically below, not via LLM
    let existing_summaries: Vec<(String, String)> = existing
        .iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| !new_topics.iter().any(|(t, _)| t == &n.topic))
        .take(30)
        .map(|n| (n.topic.clone(), n.description.clone()))
        .collect();

    for (i, (topic, description)) in new_topics.iter().enumerate() {
        if delay_ms > 0 && i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }

        // ── Free edge: topic → its domain skeleton node ───────────────────────
        if let Ok(Some(topic_node)) = db.get_node(topic) {
            if !topic_node.domain.is_empty() {
                if let Ok(Some(domain_node)) = db.get_node(&topic_node.domain) {
                    if domain_node.kind.is_domain() {
                        let kind = db::EdgeKind::PartOf;
                        if !db.edge_exists(&topic_node.id, &domain_node.id, &kind).unwrap_or(true) {
                            let edge_id = format!("{}-{}-part_of", topic_node.id, domain_node.id);
                            let _ = db.insert_edge(&Edge {
                                id: edge_id,
                                source_id: topic_node.id.clone(),
                                target_id: domain_node.id.clone(),
                                kind,
                                description: format!("{topic} is a topic within the {d} domain.", d = topic_node.domain),
                                strength: 1.0,
                                created_at: chrono::Local::now().naive_local().to_string(),
                                last_fired: None,
                                last_fired_session: None,
                            });
                        }
                    }
                }
            }
        }

        // ── LLM edges: cross-topic relationships ──────────────────────────────
        let generated = match teacher.generate_edges(topic, description, &existing_summaries) {
            Ok(edges) => edges,
            Err(e) => {
                eprintln!("  [rocky] edge generation warning: {e}");
                continue;
            }
        };

        // Resolve source node ID
        let source_id = match db.get_node(topic) {
            Ok(Some(n)) => n.id,
            _ => continue,
        };

        for edge in generated.iter().filter(|e| e.strength >= 0.6).take(4) {
            // Match target topic name to a node in the DB
            let target_node = match db.get_node(&edge.target) {
                Ok(Some(n)) => n,
                _ => continue,
            };

            let kind = EdgeKind::from_str(&edge.kind);

            // Dedup: skip if this pair+kind already exists
            if db.edge_exists(&source_id, &target_node.id, &kind).unwrap_or(true) {
                continue;
            }

            let edge_id = format!(
                "{}-{}-{}",
                source_id.replace(' ', "-"),
                target_node.id.replace(' ', "-"),
                kind.as_str()
            );

            let e = Edge {
                id: edge_id,
                source_id: source_id.clone(),
                target_id: target_node.id.clone(),
                kind,
                description: edge.description.clone(),
                strength: edge.strength.clamp(0.1, 1.0),
                created_at: chrono::Local::now().naive_local().to_string(),
                last_fired: None,
                last_fired_session: None,
            };

            if let Err(err) = db.insert_edge(&e) {
                eprintln!("  [rocky] failed to insert edge: {err}");
            }
        }
    }
}

fn show_edges(db: &Db, stats: bool) -> Result<()> {
    use db::EdgeKind;
    print_header();

    if stats {
        let (total, most_connected, most_count, avg_strength) = db.edge_stats()?;
        println!("\n  {} Edge Stats\n", "◈".bold().truecolor(6, 182, 212));
        println!("  {:<22} {}", "Total edges:".dimmed(), total.to_string().bold());
        if total > 0 {
            println!("  {:<22} {}", "Avg strength:".dimmed(), format!("{avg_strength:.2}").bold());
        }
        if !most_connected.is_empty() {
            println!(
                "  {:<22} {} {}",
                "Most connected:".dimmed(),
                most_connected.bold().truecolor(239, 159, 39),
                format!("({most_count} edges)").dimmed()
            );
        }

        // Breakdown by kind
        let edges = db.get_all_edges()?;
        let mut by_kind: std::collections::HashMap<String, (usize, f64)> = std::collections::HashMap::new();
        for e in &edges {
            let entry = by_kind.entry(e.kind.as_str().to_string()).or_insert((0, 0.0));
            entry.0 += 1;
            entry.1 += e.strength;
        }
        println!("\n  {}", "By kind:".dimmed());
        println!("  {:<22} {:<8} {}", "".dimmed(), "count".dimmed(), "avg str".dimmed());
        for kind_str in &["implies", "depends_on", "conflicts_with", "part_of"] {
            let (count, strength_sum) = by_kind.get(*kind_str).copied().unwrap_or((0, 0.0));
            let avg = if count > 0 { strength_sum / count as f64 } else { 0.0 };
            let colored_kind = match EdgeKind::from_str(kind_str) {
                EdgeKind::Implies       => kind_str.truecolor(6, 182, 212),
                EdgeKind::DependsOn     => kind_str.truecolor(239, 159, 39),
                EdgeKind::ConflictsWith => kind_str.truecolor(226, 75, 74),
                EdgeKind::PartOf        => kind_str.truecolor(29, 158, 117),
            };
            println!("    {:<20} {:<8} {}", colored_kind, count, if count > 0 { format!("{avg:.2}") } else { String::new() });
        }
        println!();
        return Ok(());
    }

    let edges = db.get_all_edges()?;

    if edges.is_empty() {
        println!(
            "\n  {}\n",
            "No edges yet. Rocky will build the implication graph as you add topics.".dimmed()
        );
        return Ok(());
    }

    println!(
        "\n  {:<30} {:<30} {:<16} {:<6}  {}",
        "SOURCE".dimmed(),
        "TARGET".dimmed(),
        "KIND".dimmed(),
        "STR".dimmed(),
        "DESCRIPTION".dimmed(),
    );
    println!("  {}", "─".repeat(110).dimmed());

    for e in &edges {
        // Resolve node IDs to topic names
        let src = db.get_node(&e.source_id)?
            .map(|n| n.topic)
            .unwrap_or_else(|| e.source_id.clone());
        let tgt = db.get_node(&e.target_id)?
            .map(|n| n.topic)
            .unwrap_or_else(|| e.target_id.clone());

        let src_str = safe_prefix(&src, 28);
        let tgt_str = safe_prefix(&tgt, 28);
        let desc_str = safe_prefix(&e.description, 48);

        let kind_colored = match e.kind {
            EdgeKind::Implies       => e.kind.as_str().truecolor(6, 182, 212).to_string(),
            EdgeKind::DependsOn     => e.kind.as_str().truecolor(239, 159, 39).to_string(),
            EdgeKind::ConflictsWith => e.kind.as_str().truecolor(226, 75, 74).to_string(),
            EdgeKind::PartOf        => e.kind.as_str().truecolor(29, 158, 117).to_string(),
        };

        println!(
            "  {:<30} {:<30} {:<25} {:.2}   {}",
            src_str,
            tgt_str,
            kind_colored,
            e.strength,
            desc_str.dimmed(),
        );
    }

    println!("\n  {} edges total\n", edges.len().to_string().bold());
    Ok(())
}

fn run_task(db: &Db, teacher: &Teacher, session: &Session, p: &personality::Personality, task: &str, mode: &str, edge_reuse: &config::EdgeReuse) -> Result<()> {
    print_header();
    p.print_rocky(false);
    println!("\n{} {task}\n", "Task:".bold());
    let repo = detect_repo_name();
    let commit_dt = head_commit_date();

    if mode == "after" && is_hotfix(task) {
        println!("  {}", "Hotfix detected — Rocky stepping back.".dimmed());
        return Ok(());
    }

    println!("{}", "Analyzing topics...".dimmed());
    let topics = teacher
        .extract_topics(task)
        .context("Failed to extract topics from task")?;

    if topics.is_empty() {
        println!("{}", "No significant topics found. Proceed freely.".truecolor(29, 158, 117));
        return Ok(());
    }

    let known_topic_names: Vec<String> = db
        .all_nodes()?
        .into_iter()
        .filter(|n| {
            let (_, _, recall) = db.node_recall(n);
            fsrs::classify(recall) == "known"
        })
        .map(|n| n.topic)
        .collect();

    // Manual invocations bypass the cooldown — the user is explicitly asking to learn.
    // Automatic triggers (git hook, agent) respect the full cooldown + budget gate.
    let (quiz_allowed, block_reason) = if mode == "manual" {
        session.can_quiz_manual()?
    } else {
        session.can_quiz()?
    };
    let budget = if quiz_allowed { session.budget_remaining()? } else { 0 };
    let mut quizzed = 0u32;
    let mut queued: Vec<String> = Vec::new();
    let mut new_count = 0u32;
    let mut stale_count = 0u32;
    let mut newly_added: Vec<(String, String)> = Vec::new(); // (topic, description)

    for topic_info in &topics {
        let topic = &topic_info.topic;
        let node = db.get_node(topic)?;
        let classification = match &node {
            None => "new",
            Some(n) => {
                let (_, _, recall) = db.node_recall(n);
                fsrs::classify(recall)
            }
        };

        match classification {
            "known" => {
                let r = node
                    .as_ref()
                    .map(|n| db.node_recall(n).2)
                    .unwrap_or(1.0);
                println!(
                    "{} {}",
                    format!("  ✓ {topic}").truecolor(29, 158, 117),
                    format!("({:.0}%)", r * 100.0).dimmed()
                );
                db.mark_encountered(topic)?;
            }
            "stale" => {
                stale_count += 1;
                let Some(n) = node.as_ref() else { continue };
                let (_, _, r) = db.node_recall(n);
                println!(
                    "{} {}",
                    format!("  ~ {topic}").truecolor(239, 159, 39),
                    format!("(recall faded to {:.0}%)", r * 100.0).dimmed()
                );
                if quiz_allowed && quizzed < budget {
                    println!("{}", "  Refreshing...".dimmed());
                    let reminder = teacher.generate_reminder(topic, n, task)?;
                    println!("\n  {} {reminder}\n", "Rocky:".truecolor(239, 159, 39).bold());
                    db.add_or_update(
                        topic,
                        0.5,
                        &Kind::from_str(&topic_info.kind),
                        &topic_info.domain,
                        &topic_info.description,
                        task,
                        None, &repo, None,
                    )?;
                    session.record_quiz()?;
                    quizzed += 1;
                } else {
                    queued.push(topic.clone());
                    queue_for_later(topic, &topic_info.kind, &topic_info.description, task);
                }
            }
            _ => {
                new_count += 1;
                if quiz_allowed && quizzed < budget {
                    let (completed, node_added) =
                        run_socratic_loop(db, teacher, topic_info, task, &known_topic_names, p, edge_reuse, &repo, commit_dt, None, None)?;
                    if completed {
                        session.record_quiz()?;
                        quizzed += 1;
                    }
                    if node_added {
                        newly_added.push((topic.clone(), topic_info.description.clone()));
                    }
                } else {
                    queued.push(topic.clone());
                    queue_for_later(topic, &topic_info.kind, &topic_info.description, task);
                }
            }
        }
    }

    // Generate edges for newly added nodes (after all user interaction is done)
    if !newly_added.is_empty() {
        generate_edges_for_new_nodes(db, teacher, &newly_added, 0);
    }

    println!();

    if !queued.is_empty() {
        println!(
            "  {}",
            format!("Queued for next session: {}", queued.join(", ")).dimmed()
        );
    }

    if !quiz_allowed && (new_count > 0 || stale_count > 0) {
        println!("  {}", block_reason.truecolor(239, 159, 39));
    } else if new_count == 0 && stale_count == 0 {
        println!("{}", "All topics are in your PKG. You're good to go.".truecolor(29, 158, 117));
    }

    let (total, known, stale, _) = db.summary()?;
    println!(
        "  {}",
        format!("PKG: {known} known | {stale} fading | {total} total").dimmed()
    );

    Ok(())
}

/// Returns `(quiz_counted, node_added)`.
#[allow(clippy::too_many_arguments)]
fn run_socratic_loop(
    db: &Db,
    teacher: &Teacher,
    topic_info: &TopicInfo,
    task: &str,
    known_topics: &[String],
    p: &personality::Personality,
    edge_reuse: &config::EdgeReuse,
    repo: &str,
    node_date: Option<chrono::NaiveDate>,
    cli_voice: Option<&voice::CliVoice>,
    pregenerated_qa: Option<&(String, String, String)>,
) -> Result<(bool, bool)> {
    let topic = &topic_info.topic;
    println!("\n{} New topic — {topic}", "Rocky:".truecolor(6, 182, 212).bold());
    println!("{}", format!("  {}", topic_info.description).dimmed());
    println!();

    // Persist a pre-generated canonical Q+A+clue once we know the node was actually
    // added — keeps the "skip queues silently" contract intact while ensuring
    // post-commit topics don't end up with empty canonical_question fields.
    // Won't overwrite an existing canonical_question (preserves manually curated Q&A).
    let save_pregenerated = |db: &Db, topic: &str| {
        if let Some((q, a, clue)) = pregenerated_qa {
            if q.is_empty() { return; }
            let already_set = db.get_node(topic).ok().flatten()
                .map(|n| !n.canonical_question.is_empty())
                .unwrap_or(false);
            if !already_set {
                db.set_canonical_qa(topic, q, a, clue).ok();
            }
        }
    };

    let mut total_score = 0.0f64;
    let mut questions_asked = 0u32;
    let mut last_question = String::new();
    let mut last_answer = String::new();
    let mut fired_edge_id: Option<String> = None;

    // Edge-aware question: if this node has an edge to a well-known concept
    // that hasn't been cross-quizzed recently, use a cross-concept question.
    let mut question = 'q: {
        if let Ok(Some(node)) = db.get_node(topic) {
            if let Ok(edges) = db.get_edges_for_node(&node.id) {
                for edge in &edges {
                    // Find the peer node (the one that isn't the current topic)
                    let peer_id = if edge.source_id == node.id {
                        &edge.target_id
                    } else {
                        &edge.source_id
                    };
                    // Peer must be well-recalled (> 0.65)
                    let peer_node = match db.get_node(peer_id) {
                        Ok(Some(n)) => n,
                        _ => continue,
                    };
                    let peer_recall = fsrs::retrievability(peer_node.stability, peer_node.last_reviewed);
                    if peer_recall < 0.65 {
                        continue;
                    }
                    // Edge must not have been fired too recently (per config)
                    let recently_fired = match edge_reuse {
                        config::EdgeReuse::Off => false, // always eligible
                        config::EdgeReuse::Days(n) => {
                            let cutoff = chrono::Local::now().date_naive()
                                - chrono::Duration::days(*n as i64);
                            edge.last_fired.as_deref().map(|s| {
                                chrono::NaiveDate::parse_from_str(safe_prefix(s, 10), "%Y-%m-%d")
                                    .map(|d| d > cutoff)
                                    .unwrap_or(false)
                            }).unwrap_or(false)
                        }
                        config::EdgeReuse::Sessions(n) => {
                            if let Some(fired_at) = edge.last_fired_session {
                                let current = db.total_quizzes().unwrap_or(0);
                                (current - fired_at) < *n as i64
                            } else {
                                false
                            }
                        }
                    };
                    if recently_fired {
                        continue;
                    }
                    // Qualifying edge found — generate cross-concept question
                    if let Ok(q) = teacher.generate_cross_concept_question(
                        topic,
                        &topic_info.description,
                        &peer_node.topic,
                        &peer_node.description,
                        edge.kind.as_str(),
                        &edge.description,
                        task,
                    ) {
                        fired_edge_id = Some(edge.id.clone());
                        break 'q q;
                    }
                }
            }
        }
        // Prefer the question_bank (rotates through least-asked), fall back to
        // canonical_question, then generate live.
        if let Ok(Some(ref n)) = db.get_node(topic) {
            if !n.question_bank.is_empty() {
                if let Some((idx, q)) = pick_least_asked(&n.question_bank) {
                    let mut bank = n.question_bank.clone();
                    bank[idx].asked_count = bank[idx].asked_count.saturating_add(1);
                    db.set_question_bank(topic, &bank).ok();
                    // Sync canonical_qa to the chosen question so answer/clue lookups below
                    // pick up the correct triple without further changes.
                    db.set_canonical_qa(topic, &q.question, &q.answer, &q.clue).ok();
                    break 'q q.question.clone();
                }
            }
            if !n.canonical_question.is_empty() {
                break 'q n.canonical_question.clone();
            }
        }
        // Prefer the diff-grounded pre-generated question over a fresh LLM call —
        // it's already richer in context and we'll persist it as canonical below.
        if let Some((q, _, _)) = pregenerated_qa {
            if !q.is_empty() {
                break 'q q.clone();
            }
        }
        teacher.generate_question(topic, &topic_info.description, task, known_topics, 1, Difficulty::Normal)?
    };

    // Track whether the initial question was canonical (pre-generated from diff)
    let pregen_q_matches = pregenerated_qa
        .map(|(q, _, _)| !q.is_empty() && q == &question)
        .unwrap_or(false);
    let is_canonical = pregen_q_matches || db.get_node(topic).ok()
        .flatten()
        .map(|n| !n.canonical_question.is_empty() && n.canonical_question == question)
        .unwrap_or(false);

    // Load canonical answer and clue for use as evaluator reference and hint.
    // Prefer the pregenerated triple (richer diff context) over whatever the DB
    // has so the evaluator and the [c] clue path can use it before the node is
    // persisted.
    let (canonical_answer, canonical_clue): (Option<String>, Option<String>) =
        if let Some((_, a, clue)) = pregenerated_qa {
            (
                if a.is_empty() { None } else { Some(a.clone()) },
                if clue.is_empty() { None } else { Some(clue.clone()) },
            )
        } else {
            db.get_node(topic).ok()
                .flatten()
                .map(|n| (
                    if n.canonical_answer.is_empty() { None } else { Some(n.canonical_answer) },
                    if n.canonical_clue.is_empty() { None } else { Some(n.canonical_clue) },
                ))
                .unwrap_or((None, None))
        };

    // Track current difficulty for adaptive re-generation
    let mut current_difficulty = Difficulty::Normal;

    while questions_asked < MAX_QUESTIONS {
        questions_asked += 1;
        let display_q = p.format_question(&question);
        let source_label = if is_canonical && questions_asked == 1 && current_difficulty == Difficulty::Normal {
            " (canonical)".dimmed().to_string()
        } else {
            " (generated)".dimmed().to_string()
        };

        // Speak question aloud in voice mode (plain text, no ANSI)
        if let Some(v) = cli_voice {
            v.speak(&question);
        }

        println!("{}{} {display_q}", format!("Q{questions_asked}.").bold(), source_label);

        let hint_line = if cli_voice.is_some() {
            "   🎤 recording — [Enter] to stop  ·  [s] simpler  [h] harder  [c] clue  [t] teach me  [x] delete  (override after stop)"
        } else {
            "   [s] simpler  [h] harder  [c] clue  [t] teach me  [x] delete  or type your answer:"
        };
        println!("{}", hint_line.dimmed());
        if cli_voice.is_none() {
            print!("   > ");
            io::stdout().flush()?;
        }

        let answer: String = read_answer_cli(cli_voice)?;
        if answer.starts_with('\x00') {
            // EOF / error sentinel
            println!("\n   Skipped.");
            break;
        }

        // Skip / quit — queue for later without touching PKG
        if answer.is_empty() {
            if let Some(msg) = p.skipped() { println!("   {msg}"); }
            else { println!("{}", "   Skipped — topic queued for next session.".truecolor(239, 159, 39)); }
            queue_for_later(topic, topic_info.kind.as_str(), &topic_info.description, task);
            return Ok((true, false));
        }

        // Delete — hard-remove from the PKG (replaces old [i] not-relevant + [e] too-easy hacks).
        // Confirms first because this cascades reviews + contexts.
        if answer.eq_ignore_ascii_case("x") {
            print!("   Delete \"{topic}\" from your PKG? This is permanent. [y/N] ");
            io::stdout().flush()?;
            let mut confirm = String::new();
            io::stdin().read_line(&mut confirm)?;
            if confirm.trim().eq_ignore_ascii_case("y") {
                let existing = db.get_node(topic).ok().flatten();
                if db.delete_node_by_topic(topic).unwrap_or(false) {
                    if let Some(n) = existing {
                        obsidian::delete_node(&n.id, &n.domain, &db.pkg_dir);
                    }
                    println!("{}", format!("   Deleted: {topic}").truecolor(226, 75, 74));
                } else {
                    println!("{}", "   Topic not found in PKG (nothing deleted).".dimmed());
                }
            } else {
                println!("{}", "   Cancelled.".dimmed());
            }
            return Ok((false, false));
        }

        // Simpler — regenerate with reduced difficulty
        if answer.eq_ignore_ascii_case("s") {
            println!("{}", "   Generating a simpler question...".dimmed());
            current_difficulty = Difficulty::Simpler;
            question = teacher.generate_question(
                topic, &topic_info.description, task, known_topics, questions_asked, Difficulty::Simpler,
            ).unwrap_or(question);
            questions_asked -= 1;
            continue;
        }

        // Harder — regenerate with increased difficulty
        if answer.eq_ignore_ascii_case("h") {
            println!("{}", "   Generating a harder question...".dimmed());
            current_difficulty = Difficulty::Harder;
            question = teacher.generate_question(
                topic, &topic_info.description, task, known_topics, questions_asked, Difficulty::Harder,
            ).unwrap_or(question);
            questions_asked -= 1;
            continue;
        }

        // Clue — show precomputed clue or generate one at runtime
        if answer.eq_ignore_ascii_case("c") {
            if let Some(ref clue) = canonical_clue {
                println!("\n   {}\n", format!("Clue: {clue}").truecolor(167, 139, 250));
            } else {
                println!("{}", "   Generating clue...".dimmed());
                match teacher.generate_clue(topic, &topic_info.description, &question) {
                    Ok(clue) => println!("\n   {}\n", format!("Clue: {clue}").truecolor(167, 139, 250)),
                    Err(_) => println!("{}", "   Could not generate clue.".dimmed()),
                }
            }
            questions_asked -= 1;
            continue;
        }

        // Fire the cross-concept edge (if any) the first time the user gives a real answer
        if let Some(edge_id) = fired_edge_id.take() {
            db.fire_edge(&edge_id).ok();
        }

        // [e] too easy was removed — it was a loophole letting users mass-mark
        // topics as known without demonstrating mastery. The new metric requires
        // an actual quiz score to drive recall_now upward.

        // Teach me — show explanation, mark with low confidence.
        // `?` is kept as a backwards-compat alias for muscle memory.
        if answer == "t" || answer == "?" {
            println!("{}", "   Fetching explanation...".dimmed());
            let explanation = teacher.generate_explanation(
                topic,
                &topic_info.description,
                &question,
                "",
                task,
            )?;
            println!("\n   {}\n", explanation.truecolor(6, 182, 212));
            println!("{}", "   Saved to PKG — revisit before your next task.".truecolor(239, 159, 39));
            db.add_or_update(
                topic,
                0.2,
                &Kind::from_str(&topic_info.kind),
                &topic_info.domain,
                &topic_info.description,
                task,
                node_date, repo, node_date,
            )?;
            save_pregenerated(db, topic);
            db.add_review(&Db::node_id_static(topic), &question, "", &explanation, 0.2).ok();
            return Ok((true, true));
        }

        // Normal answer — evaluate it
        last_question = question.clone();
        last_answer = answer.clone();

        println!("{}", "   Evaluating...".dimmed());
        let result = teacher.evaluate_answer(
            topic, &question, &answer, &topic_info.description,
            canonical_answer.as_deref(),
            p.enabled,
        )?;
        total_score += result.score;

        println!("\n   {}", result.feedback.truecolor(6, 182, 212));

        if result.understood {
            db.add_or_update(
                topic,
                result.score,
                &Kind::from_str(&topic_info.kind),
                &topic_info.domain,
                &topic_info.description,
                task,
                node_date, repo, node_date,
            )?;
            save_pregenerated(db, topic);
            db.add_review(&Db::node_id_static(topic), &question, &answer, &result.feedback, result.score).ok();
            if let Some(msg) = p.correct() { println!("   {msg}"); }
            else { println!("{}", "   Added to your PKG.".truecolor(29, 158, 117)); }
            print_milestone(db, p, topic);
            return Ok((true, true));
        }

        if let Some(followup) = result.followup {
            if questions_asked < MAX_QUESTIONS {
                if let Some(msg) = p.partial() { println!("   {msg}"); }
                println!();
                question = followup;
                continue;
            }
        }
        break;
    }

    // Exhausted questions without understanding — give the full explanation
    let avg_score = total_score / questions_asked.max(1) as f64;
    println!("{}", "\n   Let me walk you through this one.\n".truecolor(239, 159, 39));
    let explanation = teacher.generate_explanation(
        topic,
        &topic_info.description,
        &last_question,
        &last_answer,
        task,
    )?;
    println!("   {}\n", explanation.truecolor(6, 182, 212));

    if let Some(msg) = p.failed() { println!("   {msg}"); }
    else if avg_score >= 0.4 {
        println!("{}", "   Added to PKG with partial confidence — you're on the right track.".truecolor(239, 159, 39));
    } else {
        println!("{}", "   Added to PKG — come back to this one.".truecolor(226, 75, 74));
    }
    db.add_or_update(
        topic,
        avg_score,
        &Kind::from_str(&topic_info.kind),
        &topic_info.domain,
        &topic_info.description,
        task,
        node_date, repo, node_date,
    )?;
    save_pregenerated(db, topic);
    db.add_review(&Db::node_id_static(topic), &last_question, &last_answer, &explanation, avg_score).ok();
    Ok((true, true))
}

fn run_quiz_topic(db: &Db, teacher: &Teacher, session: &Session, p: &personality::Personality, query: &str, edge_reuse: &config::EdgeReuse, cli_voice: Option<&voice::CliVoice>) -> Result<()> {
    print_header();
    p.print_rocky(false);

    let repo = detect_repo_name();
    let matches = db.search_nodes(query)?;
    if matches.is_empty() {
        println!("\n  {} No topics found matching \"{}\".", "✗".truecolor(226, 75, 74), query);
        return Ok(());
    }

    println!("\n  Topics matching \"{}\":\n", query);
    for (i, node) in matches.iter().enumerate() {
        let (_, _, r) = db.node_recall(node);
        let cls = fsrs::classify(r);
        let label = format!("  [{}]  {} ({:.0}%)", i + 1, node.topic, r * 100.0);
        let colored = match cls {
            "known" => label.truecolor(29, 158, 117).to_string(),
            "stale" => label.truecolor(239, 159, 39).to_string(),
            _ => label.truecolor(226, 75, 74).to_string(),
        };
        println!("{}", colored);
        println!("       {}", node.description.dimmed());
    }

    println!();
    println!(
        "  {}",
        "Enter numbers to quiz (e.g. 1 3), 'a' for all, or Enter to cancel:".dimmed()
    );
    print!("  > ");
    io::stdout().flush()?;

    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Err(_) | Ok(0) => return Ok(()),
        Ok(_) => {}
    }
    let input = line.trim();
    if input.is_empty() {
        return Ok(());
    }

    let selected: Vec<&crate::node::Node> = if input.eq_ignore_ascii_case("a") {
        matches.iter().collect()
    } else {
        let mut sel = Vec::new();
        for part in input.split_whitespace() {
            if let Ok(n) = part.parse::<usize>() {
                if n >= 1 && n <= matches.len() {
                    sel.push(&matches[n - 1]);
                }
            }
        }
        sel
    };

    if selected.is_empty() {
        println!("  No valid selection.");
        return Ok(());
    }

    let known_topic_names: Vec<String> = db
        .all_nodes()?
        .into_iter()
        .filter(|n| fsrs::classify(db.node_recall(n).2) == "known")
        .map(|n| n.topic)
        .collect();

    let selected_count = selected.len();
    println!("\n  Quizzing {} topic{}.\n", selected_count, if selected_count == 1 { "" } else { "s" });

    for node in selected {
        let topic_info = TopicInfo {
            topic: node.topic.clone(),
            kind: node.kind.as_str().to_string(),
            domain: node.domain.clone(),
            description: node.description.clone(),
        };
        let context = node.contexts.first().map(|s| s.as_str()).unwrap_or("manual review");
        let (completed, _) = run_socratic_loop(db, teacher, &topic_info, context, &known_topic_names, p, edge_reuse, &repo, None, cli_voice, None)?;
        if completed {
            session.record_quiz()?;
        }
    }

    println!();
    let (total, known, stale, _) = db.summary()?;
    println!(
        "  {}",
        format!("PKG: {known} known | {stale} fading | {total} total").dimmed()
    );
    if let Some(msg) = p.session_done(selected_count as u32) { println!("  {msg}"); }
    println!();
    Ok(())
}

fn run_quiz(db: &Db, teacher: &Teacher, session: &Session, p: &personality::Personality, hours: u32, edge_reuse: &config::EdgeReuse, cli_voice: Option<&voice::CliVoice>) -> Result<()> {
    print_header();
    p.print_rocky(false);

    let repo = detect_repo_name();

    // Streak
    if let Ok(streak) = session.update_streak() {
        if let Some(msg) = p.streak(streak) {
            println!("  {msg}\n");
        }
    }

    // ── Step 1: Queued topics (from previous sessions that hit the cooldown) ──
    let local_log = local_log::LocalLog::open_existing();
    let queued_topics = local_log
        .as_ref()
        .and_then(|l| l.get_queued_topics().ok())
        .unwrap_or_default();

    // ── Step 2: PKG stale/gap topics ──────────────────────────────────────────
    let all_nodes: Vec<_> = db.all_nodes()?.into_iter().filter(|n| !n.kind.is_domain()).collect();
    let mut due: Vec<_> = all_nodes
        .iter()
        .filter(|n| {
            fsrs::classify(db.node_recall(n).2) != "known"
        })
        .collect();
    due.sort_by(|a, b| {
        let ra = db.node_recall(a).2;
        let rb = db.node_recall(b).2;
        ra.partial_cmp(&rb).unwrap_or(std::cmp::Ordering::Equal)
    });

    // ── Step 3: Recent prompts for additional context ─────────────────────────
    let prompt_context: Option<String> = local_log
        .as_ref()
        .and_then(|l| l.recent_prompts(hours).ok())
        .filter(|entries| !entries.is_empty())
        .map(|entries| {
            let combined = entries
                .iter()
                .take(10)
                .map(|(p, _)| p.as_str())
                .collect::<Vec<_>>()
                .join(" | ");
            println!(
                "{}",
                format!("  Using {} recent prompt{} as context.", entries.len().min(10),
                    if entries.len() == 1 { "" } else { "s" }).dimmed()
            );
            combined
        });

    if queued_topics.is_empty() && due.is_empty() && prompt_context.is_none() {
        println!("{}", "\n  Nothing to review — all topics are solid.".truecolor(29, 158, 117));
        println!("{}", "  Run some tasks or check back later.".dimmed());
        println!();
        return Ok(());
    }

    let known_topic_names: Vec<String> = all_nodes
        .iter()
        .filter(|n| fsrs::classify(db.node_recall(n).2) == "known")
        .map(|n| n.topic.clone())
        .collect();

    // ── Step 4: Quiz queued topics first (these are overdue) ─────────────────
    if !queued_topics.is_empty() {
        println!(
            "{}",
            format!("\n  {} topic{} queued from last session:\n",
                queued_topics.len(), if queued_topics.len() == 1 { "" } else { "s" }).dimmed()
        );
        for (topic, kind, description, context) in &queued_topics {
            use crate::teacher::TopicInfo;
            let topic_info = TopicInfo {
                topic: topic.clone(),
                kind: kind.clone(),
                domain: String::new(),
                description: description.clone(),
            };
            let (completed, _) = run_socratic_loop(db, teacher, &topic_info, context, &known_topic_names, p, edge_reuse, &repo, None, cli_voice, None)?;
            if completed {
                session.record_quiz()?;
                // Remove from queue now that it has been properly reviewed
                if let Some(log) = &local_log {
                    log.remove_queued_topic(topic).ok();
                }
            }
        }
    }

    // ── Step 5: Quiz PKG-due topics ───────────────────────────────────────────
    if !due.is_empty() {
        println!(
            "{}",
            format!("\n  {} topic{} need review:\n", due.len(), if due.len() == 1 { "" } else { "s" }).dimmed()
        );
    }

    let context = prompt_context.as_deref().unwrap_or("general review");

    for node in &due {
        let topic = &node.topic;
        let (_, _, r) = db.node_recall(node);
        let classification = fsrs::classify(r);

        if classification == "stale" {
            println!(
                "{} {}",
                format!("  ~ {topic}").truecolor(239, 159, 39),
                format!("(faded to {:.0}%)", r * 100.0).dimmed()
            );
            let reminder = teacher.generate_reminder(topic, node, context)?;
            println!("\n  {} {reminder}\n", "Rocky:".truecolor(239, 159, 39).bold());
            db.add_or_update(
                topic, 0.5, &node.kind, &node.domain, &node.description, context, None, &repo, None,
            )?;
            session.record_quiz()?;
        } else {
            // gap — run full Socratic loop
            use crate::teacher::TopicInfo;
            let topic_info = TopicInfo {
                topic: node.topic.clone(),
                kind: node.kind.as_str().to_string(),
            domain: node.domain.clone(),
                description: node.description.clone(),
            };
            let (completed, _) = run_socratic_loop(db, teacher, &topic_info, context, &known_topic_names, p, edge_reuse, &repo, None, cli_voice, None)?;
            if completed {
                session.record_quiz()?;
            }
        }
    }

    // ── Step 4: Extract and quiz on any prompt-derived topics not in PKG ──────
    if let Some(combined) = &prompt_context {
        println!("{}", "\n  Checking recent prompts for new topics...".dimmed());
        let prompt_topics = teacher.extract_topics(combined)?;
        let new_from_prompts: Vec<_> = prompt_topics
            .iter()
            .filter(|t| {
                matches!(db.get_node(&t.topic), Ok(None))
            })
            .collect();

        for topic_info in new_from_prompts {
            let (completed, _) = run_socratic_loop(db, teacher, topic_info, combined, &known_topic_names, p, edge_reuse, &repo, None, cli_voice, None)?;
            if completed {
                session.record_quiz()?;
            }
        }
    }

    println!();
    let (total, known, stale, _) = db.summary()?;
    println!(
        "  {}",
        format!("PKG: {known} known | {stale} fading | {total} total").dimmed()
    );
    if let Some(msg) = p.session_done(0) { println!("  {msg}"); }
    println!();
    Ok(())
}

fn delete_topics(
    db: &Db,
    pkg_dir: &std::path::Path,
    query: Option<&str>,
    since: Option<&str>,
    before: Option<&str>,
) -> Result<()> {
    // Must have at least one filter
    if query.is_none() && since.is_none() && before.is_none() {
        println!("  {} Provide a search query, --since DATE, --before DATE, or a combination.", "✗".truecolor(226, 75, 74));
        return Ok(());
    }

    // Build candidate list
    let mut matches: Vec<node::Node> = if since.is_some() || before.is_some() {
        let mut nodes = db.get_nodes_by_date(since, before)?;
        // Further filter by text query if also provided
        if let Some(q) = query {
            let q = q.to_lowercase();
            nodes.retain(|n| n.topic.to_lowercase().contains(&q) || n.description.to_lowercase().contains(&q));
        }
        nodes
    } else {
        db.search_nodes(query.unwrap_or(""))?
    };

    // Never surface domain skeleton nodes
    matches.retain(|n| !n.kind.is_domain());

    if matches.is_empty() {
        println!("  {} No topics found.", "✗".truecolor(226, 75, 74));
        return Ok(());
    }

    // Heading
    let heading = match (query, since, before) {
        (Some(q), None, None) => format!("Matches for \"{}\"", q),
        (None, Some(s), None) => format!("Topics added since {s}"),
        (None, None, Some(b)) => format!("Topics added before {b}"),
        (None, Some(s), Some(b)) => format!("Topics added between {s} and {b}"),
        (Some(q), Some(s), None) => format!("\"{}\" added since {s}", q),
        (Some(q), None, Some(b)) => format!("\"{}\" added before {b}", q),
        (Some(q), Some(s), Some(b)) => format!("\"{}\" added between {s} and {b}", q),
        (None, None, None) => unreachable!(),
    };
    println!("\n  {}:\n", heading);

    for (i, node) in matches.iter().enumerate() {
        let (_, _, r) = db.node_recall(node);
        let cls = fsrs::classify(r);
        let color_fn: fn(&str) -> colored::ColoredString = match cls {
            "known" => |s| s.truecolor(29, 158, 117),
            "stale" => |s| s.truecolor(239, 159, 39),
            _ => |s| s.truecolor(226, 75, 74),
        };
        println!(
            "  {}  {} {}",
            format!("[{}]", i + 1).bold(),
            color_fn(&node.topic),
            format!("({:.0}% recall · {} · added {})", r * 100.0, node.kind.as_str(), node.created_at).dimmed(),
        );
        if !node.description.is_empty() {
            println!("       {}", node.description.dimmed());
        }
    }

    println!();
    if matches.len() == 1 {
        print!("  Delete \"{}\"? [y/N] ", matches[0].topic);
    } else {
        print!("  Enter number to delete, \"all\" to delete all, or Enter to cancel: ");
    }
    io::stdout().flush()?;

    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let input = input.trim();

    if input.is_empty() || input.eq_ignore_ascii_case("n") {
        println!("  Cancelled.");
        return Ok(());
    }

    let to_delete: Vec<&node::Node> = if matches.len() == 1
        && (input.eq_ignore_ascii_case("y") || input == "1")
    {
        vec![&matches[0]]
    } else if input.eq_ignore_ascii_case("all") {
        matches.iter().collect()
    } else if let Ok(n) = input.parse::<usize>() {
        if n == 0 || n > matches.len() {
            println!("  {} Invalid selection.", "✗".truecolor(226, 75, 74));
            return Ok(());
        }
        vec![&matches[n - 1]]
    } else {
        println!("  Cancelled.");
        return Ok(());
    };

    for node in &to_delete {
        db.delete_node(&node.id)?;
        obsidian::delete_node(&node.id, &node.domain, pkg_dir);
        println!("  {} Deleted \"{}\".", "✓".truecolor(29, 158, 117), node.topic);
    }

    Ok(())
}

const MAX_DIFF_CHARS: usize = 12_000;

fn read_diff(git_ref: Option<&str>, staged: bool) -> Result<(String, String)> {
    // Returns (commit_msg, diff_text)
    use std::process::Command;

    if staged {
        let diff = Command::new("git").args(["diff", "--cached"]).output()?;
        let msg = Command::new("git")
            .args(["diff", "--cached", "--stat"])
            .output()?;
        return Ok((
            String::from_utf8_lossy(&msg.stdout).trim().to_string(),
            truncate_diff(&String::from_utf8_lossy(&diff.stdout)),
        ));
    }

    // Get commit message
    let commit_msg = match git_ref {
        Some(r) => {
            let out = Command::new("git")
                .args(["log", "-1", "--pretty=%B", r])
                .output()?;
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        None => {
            let out = Command::new("git")
                .args(["log", "-1", "--pretty=%B"])
                .output()?;
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
    };

    // Get diff (fall back to `git show` on single-commit repos where HEAD~1 doesn't exist)
    let diff_out = match git_ref {
        Some(r) => Command::new("git").args(["diff", r, "HEAD"]).output()?,
        None => {
            let out = Command::new("git").args(["diff", "HEAD~1", "HEAD"]).output()?;
            if out.status.success() {
                out
            } else {
                Command::new("git").args(["show", "--format=", "HEAD"]).output()?
            }
        }
    };

    let diff = String::from_utf8_lossy(&diff_out.stdout).to_string();
    if diff.trim().is_empty() {
        anyhow::bail!("No diff found. Make sure there is at least one commit, or use --staged for staged changes.");
    }

    Ok((commit_msg, truncate_diff(&diff)))
}

/// Safe UTF-8 prefix slice of at most `max_chars` Unicode scalar values.
fn safe_prefix(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

fn truncate_diff(diff: &str) -> String {
    // Find the byte position of the (MAX_DIFF_CHARS + 1)th char. char_indices
    // always yields valid char boundaries, so slicing at one is safe even if
    // the diff contains multi-byte chars (e.g. box-drawing glyphs in commit
    // messages — was a real panic source).
    let cut = match diff.char_indices().nth(MAX_DIFF_CHARS) {
        Some((byte_pos, _)) => byte_pos,
        None => return diff.to_string(),  // diff fits — return whole
    };
    let truncated = &diff[..cut];
    let end = truncated.rfind('\n').unwrap_or(cut);
    format!(
        "{}\n\n[... diff truncated at {MAX_DIFF_CHARS} chars ...]",
        &diff[..end]
    )
}

#[allow(clippy::too_many_arguments)]
fn run_diff(
    db: &Db,
    teacher: &Teacher,
    session: &Session,
    p: &personality::Personality,
    git_ref: Option<&str>,
    staged: bool,
    edge_reuse: &config::EdgeReuse,
    cfg: &Config,
) -> Result<()> {
    print_header();

    let (commit_msg, diff) = read_diff(git_ref, staged)
        .context("Failed to read git diff — are you in a git repository?")?;

    let label = if staged {
        "staged changes".to_string()
    } else {
        commit_msg.lines().next().unwrap_or("last commit").to_string()
    };
    let repo = detect_repo_name();
    let project_summary = load_or_create_project_summary(&cfg.rocky_dir, &repo, teacher);

    println!("\n{} {label}\n", "Diff:".bold());
    println!("{}", "Analyzing code changes...".dimmed());

    let topics = teacher
        .extract_topics_from_diff(&commit_msg, &diff)
        .context("Failed to extract topics from diff")?;

    if topics.is_empty() {
        println!("{}", "No significant topics found in this diff.".truecolor(29, 158, 117));
        return Ok(());
    }

    let known_topic_names: Vec<String> = db
        .all_nodes()?
        .into_iter()
        .filter(|n| {
            fsrs::classify(db.node_recall(n).2) == "known"
        })
        .map(|n| n.topic)
        .collect();

    // rocky diff is always a manual invocation — bypass cooldown, check budget only.
    let (quiz_allowed, block_reason) = session.can_quiz_manual()?;
    let budget = if quiz_allowed { session.budget_remaining()? } else { 0 };
    let mut quizzed = 0u32;
    let mut queued: Vec<String> = Vec::new();
    let mut new_count = 0u32;
    let mut stale_count = 0u32;
    let mut newly_added: Vec<(String, String)> = Vec::new();

    for topic_info in &topics {
        let topic = &topic_info.topic;
        let node = db.get_node(topic)?;
        let classification = match &node {
            None => "new",
            Some(n) => fsrs::classify(db.node_recall(n).2),
        };

        match classification {
            "known" => {
                let r = node
                    .as_ref()
                    .map(|n| db.node_recall(n).2)
                    .unwrap_or(1.0);
                println!(
                    "{} {}",
                    format!("  ✓ {topic}").truecolor(29, 158, 117),
                    format!("({:.0}%)", r * 100.0).dimmed()
                );
                db.mark_encountered(topic)?;
            }
            "stale" => {
                stale_count += 1;
                let Some(n) = node.as_ref() else { continue };
                let (_, _, r) = db.node_recall(n);
                println!(
                    "{} {}",
                    format!("  ~ {topic}").truecolor(239, 159, 39),
                    format!("(recall faded to {:.0}%)", r * 100.0).dimmed()
                );
                if quiz_allowed && quizzed < budget {
                    println!("{}", "  Refreshing...".dimmed());
                    let reminder = teacher.generate_reminder(topic, n, &label)?;
                    println!("\n  {} {reminder}\n", "Rocky:".truecolor(239, 159, 39).bold());
                    db.add_or_update(
                        topic,
                        0.5,
                        &Kind::from_str(&topic_info.kind),
                        &topic_info.domain,
                        &topic_info.description,
                        &label,
                        None, &repo, None,
                    )?;
                    session.record_quiz()?;
                    quizzed += 1;
                } else {
                    queued.push(topic.clone());
                    queue_for_later(topic, &topic_info.kind, &topic_info.description, &label);
                }
            }
            _ => {
                new_count += 1;
                if quiz_allowed && quizzed < budget {
                    // Pre-generate canonical Q+A+clue from the diff so this topic
                    // ends up with a stored canonical_question once the loop adds it.
                    // Failure is silent — the loop falls back to a live LLM call.
                    let pregen = teacher.generate_question_and_answer(
                        topic, &topic_info.description, &commit_msg, &diff, &project_summary,
                    ).ok();
                    let (completed, node_added) =
                        run_socratic_loop(db, teacher, topic_info, &label, &known_topic_names, p, edge_reuse, &repo, None, None, pregen.as_ref())?;
                    if completed {
                        session.record_quiz()?;
                        quizzed += 1;
                    }
                    if node_added {
                        newly_added.push((topic.clone(), topic_info.description.clone()));
                    }
                } else {
                    queued.push(topic.clone());
                    queue_for_later(topic, &topic_info.kind, &topic_info.description, &label);
                }
            }
        }
    }

    if !newly_added.is_empty() {
        generate_edges_for_new_nodes(db, teacher, &newly_added, 0);
    }

    println!();
    if !queued.is_empty() {
        println!(
            "  {}",
            format!("Queued for next session: {}", queued.join(", ")).dimmed()
        );
    }
    if !quiz_allowed && (new_count > 0 || stale_count > 0) {
        println!("  {}", block_reason.truecolor(239, 159, 39));
    } else if new_count == 0 && stale_count == 0 {
        println!("{}", "All topics already in your PKG.".truecolor(29, 158, 117));
    }

    let (total, known, stale, _) = db.summary()?;
    println!(
        "  {}",
        format!("PKG: {known} known | {stale} fading | {total} total").dimmed()
    );
    Ok(())
}

fn run_export(db: &Db, cfg: &Config) -> Result<()> {
    let nodes = db.all_nodes()?;
    if nodes.is_empty() {
        // Still write dashboard pages so user can see empty-state queries
        obsidian::write_dashboard_pages(&cfg.pkg_dir)?;
        println!("  PKG is empty — no topic files to export.");
        println!(
            "  {} Dashboard pages written to {}",
            "✓".truecolor(29, 158, 117),
            cfg.pkg_dir.display()
        );
        return Ok(());
    }
    let edges = db.get_all_edges().unwrap_or_default();
    let count = obsidian::write_all(db, &nodes, &edges, &cfg.pkg_dir)?;
    println!(
        "  {} Exported {count} topic{} + dashboard to {}",
        "✓".truecolor(29, 158, 117),
        if count == 1 { "" } else { "s" },
        cfg.pkg_dir.display()
    );
    println!(
        "  {}",
        "Open 'Rocky Dashboard.md' and 'Rocky Review Queue.md' in Obsidian.".dimmed()
    );
    Ok(())
}

fn detect_agent_source(source_override: Option<&str>) -> String {
    if let Some(s) = source_override {
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if std::env::var("ANTIGRAVITY_CLI").is_ok() || std::env::var("AGY_SESSION").is_ok() {
        "agy".to_string()
    } else if std::env::var("OPENCODE").is_ok() {
        "opencode".to_string()
    } else if std::env::var("CLAUDECODE").is_ok() || std::env::var("CLAUDE_CODE_ENTRYPOINT").is_ok() {
        "claude".to_string()
    } else {
        "agent".to_string()
    }
}

fn run_hook(source_override: Option<&str>) -> Result<()> {
    // Only log if this project has Rocky hooks installed — never log globally.
    if !local_log::is_hook_installed() {
        return Ok(());
    }

    let mut input = String::new();
    io::stdin().lock().read_to_string(&mut input).ok();
    let trimmed_input = input.trim();
    if trimmed_input.is_empty() {
        return Ok(());
    }

    let prompt_opt: Option<String> = if let Ok(data) = serde_json::from_str::<serde_json::Value>(trimmed_input) {
        data.get("prompt")
            .or_else(|| data.get("user_prompt"))
            .or_else(|| data.get("message"))
            .or_else(|| data.get("text"))
            .or_else(|| data.get("lastUserInput"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
    } else {
        Some(trimmed_input.to_string())
    };

    if let Some(prompt) = prompt_opt {
        if !prompt.is_empty() {
            // Per-project log (legacy, feeds `rocky logs`).
            if let Some(log) = local_log::LocalLog::open_if_configured() {
                log.log_prompt(&prompt).ok();
            }
            // Global PromptIQ log (canonical store, feeds /api/prompt-iq).
            let project = local_log::repo_root().to_string_lossy().to_string();
            let source = detect_agent_source(source_override);
            let _ = promptiq::log_prompt(&prompt, &source, &project);
        }
    }
    Ok(())
}

fn run_queue() -> Result<()> {
    print_header();
    match local_log::LocalLog::open_existing() {
        None => {
            println!("\n  No queue found for this project.");
            println!("  {}", "Run `rocky install` or `rocky install prompt` to enable logging here.".dimmed());
        }
        Some(log) => {
            let topics = log.get_queued_topics()?;
            if topics.is_empty() {
                println!("{}", "\n  No topics queued — queue is clear.".dimmed());
            } else {
                println!(
                    "\n  {} queued topic{} (not yet in PKG):\n",
                    topics.len(),
                    if topics.len() == 1 { "" } else { "s" }
                );
                for (topic, kind, description, context) in &topics {
                    println!("  {} {}", "·".truecolor(239, 159, 39), topic.bold());
                    println!("    {} · {}", kind.dimmed(), description.dimmed());
                    if !context.is_empty() {
                        println!("    {}", format!("from: {context}").dimmed());
                    }
                    println!();
                }
                println!("  {}", "Run  rocky quiz  to work through the queue.".dimmed());
            }
        }
    }
    println!();
    Ok(())
}

fn run_logs() -> Result<()> {
    print_header();
    match local_log::LocalLog::open_existing() {
        None => {
            println!("\n  No local log found.");
            println!("  {}", "Run `rocky install` in this project to enable prompt logging.".dimmed());
        }
        Some(log) => {
            let entries = log.recent_prompts(24)?;
            if entries.is_empty() {
                println!("{}", "\n  No prompts logged in the last 24 hours.".dimmed());
            } else {
                println!("\n  {} prompt{} in the last 24h:\n", entries.len(), if entries.len() == 1 { "" } else { "s" });
                for (prompt, logged_at) in &entries {
                    let time: String = logged_at.chars().skip(11).take(5).collect();
                    let time = if time.is_empty() { logged_at.as_str() } else { time.as_str() };
                    println!("  {} {}", time.dimmed(), prompt);
                }
            }
        }
    }
    println!();
    Ok(())
}

// ── git & agent hooks ─────────────────────────────────────────────────────────

fn rocky_bin_path() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rocky".into())
}


const ROCKY_HOOK_START: &str = "# rocky-managed-start";
const ROCKY_HOOK_END: &str = "# rocky-managed-end";

fn shell_quote_path(p: &str) -> String {
    if p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':')) {
        p.to_string()
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    }
}

fn uninstall_git_hook() -> Result<(bool, String)> {
    let hook_path = local_log::git_post_commit_hook_path();
    if !hook_path.exists() {
        return Ok((false, "no hook found".into()));
    }
    let content = std::fs::read_to_string(&hook_path)?;
    if !content.contains(ROCKY_HOOK_START) && !content.contains("rocky post-commit") && !content.contains("rocky diff") {
        return Ok((false, "hook not managed by Rocky".into()));
    }

    let mut out_lines = Vec::new();
    let mut inside_block = false;
    for line in content.lines() {
        if line.trim() == ROCKY_HOOK_START {
            inside_block = true;
            continue;
        }
        if line.trim() == ROCKY_HOOK_END {
            inside_block = false;
            continue;
        }
        if inside_block {
            continue;
        }
        // Legacy unmanaged single-line installs
        let t = line.trim();
        if t.ends_with("rocky post-commit") || t.ends_with("rocky diff") {
            continue;
        }
        out_lines.push(line);
    }

    let cleaned = out_lines.join("\n");
    if cleaned.trim().is_empty() || cleaned.trim() == "#!/bin/sh" {
        std::fs::remove_file(&hook_path)?;
    } else {
        std::fs::write(&hook_path, format!("{cleaned}\n"))?;
    }
    Ok((true, "git post-commit hook removed".into()))
}

fn claude_settings_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".claude").join("settings.json"))
}

fn gemini_hooks_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".gemini").join("config").join("hooks.json"))
}

fn read_json_object_strict(path: &std::path::Path) -> Result<serde_json::Value> {
    if !path.exists() {
        return Ok(serde_json::json!({}));
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading {}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let val: serde_json::Value = serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not valid JSON — refusing to overwrite it; please fix syntax errors and retry",
            path.display()
        )
    })?;
    if !val.is_object() {
        anyhow::bail!("{} must be a JSON object", path.display());
    }
    Ok(val)
}

fn write_json_atomic(path: &std::path::Path, val: &serde_json::Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.rocky-tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(val)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn format_hook_command(bin: &str) -> String {
    if bin.contains(char::is_whitespace) {
        let escaped = bin.replace('"', "\\\"");
        format!("\"{escaped}\" hook")
    } else {
        format!("{bin} hook")
    }
}

fn is_rocky_hook_cmd(c: &str, expected: &str) -> bool {
    c == expected
        || c == "rocky hook"
        || c.ends_with("/rocky hook")
        || c.ends_with("\\rocky.exe hook")
        || c.ends_with("/rocky\" hook")
        || c.ends_with("\\rocky.exe\" hook")
}

fn install_agent_hook() -> Result<(bool, String)> {
    let mut msgs = Vec::new();
    let mut any_installed = false;

    // Use the resolved binary path so the hook works regardless of shell PATH
    let rocky_bin = rocky_bin_path();
    let cmd = format_hook_command(&rocky_bin);

    // 1. Antigravity / AGY (~/.gemini/config/hooks.json)
    if let Some(gemini_hooks) = gemini_hooks_path() {
        if let Some(parent) = gemini_hooks.parent() {
            if parent.exists() || dirs::home_dir().map(|h| h.join(".gemini").exists()).unwrap_or(false) {
                let mut hooks_obj = read_json_object_strict(&gemini_hooks)?;

                let rocky_entry = hooks_obj
                    .as_object_mut()
                    .map(|obj| obj.entry("rocky-promptiq").or_insert(serde_json::json!({})));

                if let Some(rocky_val) = rocky_entry {
                    let pre_inv = rocky_val
                        .as_object_mut()
                        .map(|obj| obj.entry("PreInvocation").or_insert(serde_json::json!([])));

                    if let Some(arr_val) = pre_inv {
                        if let Some(arr) = arr_val.as_array_mut() {
                            let already = arr.iter().any(|v| {
                                v.get("command")
                                    .and_then(|c| c.as_str())
                                    .map(|c| is_rocky_hook_cmd(c, &cmd))
                                    .unwrap_or(false)
                            });
                            if !already {
                                arr.push(serde_json::json!({
                                    "type": "command",
                                    "command": cmd
                                }));
                                write_json_atomic(&gemini_hooks, &hooks_obj)?;
                                msgs.push(format!("Antigravity hook installed → {}", gemini_hooks.display()));
                                any_installed = true;
                            } else {
                                msgs.push("Antigravity hook already installed".into());
                            }
                        }
                    }
                }
            }
        }
    }

    // 2. Claude Code (~/.claude/settings.json)
    if let Some(claude_path) = claude_settings_path() {
        let parent = claude_path.parent();
        if parent.map(|p| p.exists()).unwrap_or(false) || dirs::home_dir().map(|h| h.join(".claude").exists()).unwrap_or(false) {
            let mut settings = read_json_object_strict(&claude_path)?;

            let hooks = settings
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("settings.json is not a JSON object"))?
                .entry("hooks")
                .or_insert(serde_json::json!({}));

            let submit = hooks
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("hooks is not a JSON object"))?
                .entry("UserPromptSubmit")
                .or_insert(serde_json::json!([]));

            let arr = submit
                .as_array_mut()
                .ok_or_else(|| anyhow::anyhow!("UserPromptSubmit is not an array"))?;

            let already = arr.iter().any(|v| {
                let in_nested = v.get("hooks")
                    .and_then(|h| h.as_array())
                    .map(|hooks| hooks.iter().any(|h| {
                        h.get("command").and_then(|c| c.as_str())
                            .map(|c| is_rocky_hook_cmd(c, &cmd))
                            .unwrap_or(false)
                    }))
                    .unwrap_or(false);
                let in_flat = v.get("command").and_then(|c| c.as_str())
                    .map(|c| is_rocky_hook_cmd(c, &cmd))
                    .unwrap_or(false);
                in_nested || in_flat
            });

            if !already {
                let entry = serde_json::json!({
                    "hooks": [{"command": cmd, "type": "command"}]
                });
                arr.push(entry);

                write_json_atomic(&claude_path, &settings)?;
                msgs.push(format!("Claude hook installed → {}", claude_path.display()));
                any_installed = true;
            } else {
                msgs.push("Claude hook already installed".into());
            }
        }
    }

    if msgs.is_empty() {
        Ok((false, "no supported agent configurations found to install hook".into()))
    } else {
        Ok((any_installed, msgs.join("; ")))
    }
}

fn uninstall_agent_hook() -> Result<(bool, String)> {
    let mut msgs = Vec::new();
    let mut any_removed = false;

    // 1. Antigravity / AGY
    if let Some(gemini_hooks) = gemini_hooks_path() {
        if gemini_hooks.exists() {
            let mut hooks_obj = read_json_object_strict(&gemini_hooks)?;
            let removed = hooks_obj
                .as_object_mut()
                .map(|obj| obj.remove("rocky-promptiq").is_some())
                .unwrap_or(false);
            if removed {
                write_json_atomic(&gemini_hooks, &hooks_obj)?;
                msgs.push(format!("Antigravity hook removed from {}", gemini_hooks.display()));
                any_removed = true;
            }
        }
    }

    // 2. Claude Code
    if let Some(path) = claude_settings_path() {
        if path.exists() {
            let mut settings = read_json_object_strict(&path)?;

            let removed = if let Some(arr) = settings
                .get_mut("hooks")
                .and_then(|h| h.get_mut("UserPromptSubmit"))
                .and_then(|v| v.as_array_mut())
            {
                let before = arr.len();
                arr.retain(|v| {
                    let is_flat = v.get("command")
                        .and_then(|c| c.as_str())
                        .map(|c| is_rocky_hook_cmd(c, "rocky hook"))
                        .unwrap_or(false);
                    let is_nested = v.get("hooks")
                        .and_then(|h| h.as_array())
                        .map(|hooks| hooks.iter().any(|h| {
                            h.get("command").and_then(|c| c.as_str())
                                .map(|c| is_rocky_hook_cmd(c, "rocky hook"))
                                .unwrap_or(false)
                        }))
                        .unwrap_or(false);
                    !is_flat && !is_nested
                });
                arr.len() < before
            } else {
                false
            };

            if removed {
                write_json_atomic(&path, &settings)?;
                msgs.push("Claude hook removed".into());
                any_removed = true;
            }
        }
    }

    if msgs.is_empty() {
        Ok((false, "agent hook settings not found".into()))
    } else {
        Ok((any_removed, msgs.join("; ")))
    }
}

/// Like install_git_hook but uses queue-mode (`rocky post-commit`) so commits
/// stay fast and the Stop hook handles enrichment in one batch at session end.
/// Install the git post-commit hook in queue mode — every commit silently
/// enqueues its diff for the `/rocky-checkpoint` skill to drain at session
/// end. No LLM call from the hook itself, so it's safe to run as a default.
///
/// If a legacy `rocky diff` hook is already present (the pre-queue interactive
/// path), it's transparently replaced with the queue-mode invocation so users
/// who installed earlier versions get fixed by re-running `rocky install`.
fn install_git_hook() -> Result<(bool, String)> {
    let root = local_log::repo_root();
    if !root.join(".git").exists() {
        return Ok((false, "not a git repository".into()));
    }
    let hook_path = local_log::git_post_commit_hook_path();
    let bin = rocky_bin_path();
    let quoted_bin = shell_quote_path(&bin);
    let cmd = format!("{quoted_bin} post-commit");
    let block = format!("{ROCKY_HOOK_START}\n{cmd}\n{ROCKY_HOOK_END}\n");

    if hook_path.exists() {
        let existing = std::fs::read_to_string(&hook_path)?;
        if existing.contains(ROCKY_HOOK_START) || existing.contains("rocky post-commit") {
            return Ok((false, "queue-mode git hook already installed".into()));
        }
        // Replace any prior `rocky diff` invocation with the managed queue block
        if existing.contains("rocky diff") || existing.contains(&format!("{bin} diff")) {
            let updated = existing
                .replace(&format!("{bin} diff"), &format!("{ROCKY_HOOK_START}\n{cmd}\n{ROCKY_HOOK_END}"))
                .replace("rocky diff", &format!("{ROCKY_HOOK_START}\n{cmd}\n{ROCKY_HOOK_END}"));
            std::fs::write(&hook_path, updated)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755));
            }
            local_log::ensure_gitignored()?;
            return Ok((true, "git hook upgraded from legacy `rocky diff` to queue mode".into()));
        }
        let appended = format!("{}\n{block}", existing.trim_end());
        std::fs::write(&hook_path, appended)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755));
        }
    } else {
        if let Some(parent) = hook_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&hook_path, format!("#!/bin/sh\n{block}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    local_log::ensure_gitignored()?;
    Ok((true, "git post-commit hook installed in queue mode".into()))
}

// ── skill-facing CLI primitives ──────────────────────────────────────────────
//
// These commands exist for the rocky-checkpoint and rocky-quiz agent skills.
// They are pure storage/lookup wrappers — no LLM calls — so the agent (which is
// already running and has full context) does the thinking, and Rocky just records
// the result.

fn project_path_str() -> Result<String> {
    Ok(local_log::repo_root()
        .to_string_lossy()
        .to_string())
}

fn project_repo_name() -> String {
    local_log::repo_root()
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn node_to_json(db: &Db, n: &node::Node) -> serde_json::Value {
    let (r, m, recall) = db.node_recall(n);
    serde_json::json!({
        "id": n.id,
        "topic": n.topic,
        "kind": n.kind.as_str(),
        "domain": n.domain,
        "description": n.description,
        "difficulty": n.difficulty,
        "stability": n.stability,
        "retrievability": r,
        "mastery": m,
        "recall_now": recall,
        "classification": fsrs::classify(recall),
        "last_reviewed": n.last_reviewed.to_string(),
        "last_encountered": n.last_encountered.to_string(),
        "review_count": n.review_count,
        "encounter_count": n.encounter_count,
        "created_at": n.created_at.to_string(),
        "contexts": n.contexts,
        "source_commits": n.source_commits,
        "canonical_question": n.canonical_question,
        "canonical_answer": n.canonical_answer,
        "canonical_clue": n.canonical_clue,
        "question_bank": n.question_bank,
        "repo": n.repo,
        "repos": n.repos,
    })
}

fn emit_topics_json(
    db: &Db,
    since: Option<&str>,
    domain: Option<&str>,
    repo: Option<&str>,
) -> Result<()> {
    let cutoff: Option<chrono::NaiveDate> = since.and_then(parse_since_days).map(|days| {
        chrono::Local::now().date_naive() - chrono::Duration::days(days)
    });
    let nodes: Vec<serde_json::Value> = db.all_nodes()?
        .into_iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| cutoff.is_none_or(|c| n.created_at >= c))
        .filter(|n| matches_domain_and_repo(n, domain, repo))
        .map(|n| node_to_json(db, &n))
        .collect();
    println!("{}", serde_json::to_string_pretty(&nodes)?);
    Ok(())
}

fn emit_project_context_json(db: &Db) -> Result<()> {
    let project_path = project_path_str()?;
    let ctx = db.get_project_context(&project_path)?;
    let value = match ctx {
        Some(c) => serde_json::json!({
            "project_path": project_path,
            "summary": c.summary,
            "sources": c.sources,
            "last_explored_at": c.last_explored_at,
            "commits_since_explore": c.commits_since_explore,
        }),
        None => serde_json::json!({
            "project_path": project_path,
            "summary": null,
            "sources": [],
            "last_explored_at": null,
            "commits_since_explore": 0,
        }),
    };
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn set_project_context_json(db: &Db, summary: &str, sources: &[String]) -> Result<()> {
    let project_path = project_path_str()?;
    db.upsert_project_context(&project_path, summary.trim(), sources)?;
    emit_project_context_json(db)
}

fn emit_checkpoint_diff_json(db: &Db) -> Result<()> {
    let project_path = project_path_str()?;
    let pending = db.peek_pending_diffs(&project_path)?;
    let commits: Vec<serde_json::Value> = pending.iter().map(|p| serde_json::json!({
        "id": p.id,
        "sha": p.commit_sha,
        "subject": p.commit_msg.lines().next().unwrap_or("").to_string(),
        "message": p.commit_msg,
        "diff": p.diff,
        "queued_at": p.queued_at,
    })).collect();
    let envelope = serde_json::json!({
        "project_path": project_path,
        "pending_count": commits.len(),
        "commits": commits,
    });
    println!("{}", serde_json::to_string_pretty(&envelope)?);
    Ok(())
}

fn run_checkpoint_mark(db: &Db, up_to_id: Option<i64>) -> Result<()> {
    let project_path = project_path_str()?;
    let drained = db.drain_pending_diffs_up_to(&project_path, up_to_id)?;
    let envelope = serde_json::json!({
        "project_path": project_path,
        "drained": drained.len(),
        "up_to_id": up_to_id,
    });
    println!("{}", serde_json::to_string_pretty(&envelope)?);
    Ok(())
}

/// Emit recent git commits + diffs as JSON for agent-driven backfill.
/// Mirrors the envelope shape used by `emit_checkpoint_diff_json` so the
/// /rocky-backfill skill can reuse the same iteration shape as /rocky-checkpoint.
fn emit_checkpoint_history_json(limit: usize, all_authors: bool) -> Result<()> {
    use std::process::Command;
    let project_path = project_path_str()?;

    let mut log_args: Vec<String> = vec!["log".into(), "--pretty=format:%H".into()];
    if !all_authors {
        let out = Command::new("git").args(["config", "user.email"]).output()?;
        let email = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if email.is_empty() {
            anyhow::bail!("could not read git user.email — pass --all-authors to skip filtering");
        }
        log_args.push(format!("--author={email}"));
    }
    let log_out = Command::new("git").args(&log_args).output()
        .context("failed to run git log — are you in a git repository?")?;
    if !log_out.status.success() {
        anyhow::bail!("git log failed: {}", String::from_utf8_lossy(&log_out.stderr));
    }
    let shas: Vec<String> = String::from_utf8_lossy(&log_out.stdout)
        .lines()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .take(limit)
        .collect();

    let mut commits: Vec<serde_json::Value> = Vec::with_capacity(shas.len());
    for sha in &shas {
        let msg_out = Command::new("git")
            .args(["log", "-1", "--pretty=%B", sha])
            .output()?;
        let commit_msg = String::from_utf8_lossy(&msg_out.stdout).trim().to_string();
        let subject = commit_msg.lines().next().unwrap_or("").to_string();

        let raw_diff = {
            let diff_out = Command::new("git")
                .args(["diff", &format!("{sha}^"), sha, "--"])
                .output()?;
            if diff_out.status.success() {
                String::from_utf8_lossy(&diff_out.stdout).to_string()
            } else {
                let show_out = Command::new("git")
                    .args(["show", "--format=", sha])
                    .output()?;
                String::from_utf8_lossy(&show_out.stdout).to_string()
            }
        };
        let diff = truncate_to(raw_diff.trim(), MAX_BACKFILL_DIFF_CHARS).to_string();

        commits.push(serde_json::json!({
            "sha": sha,
            "subject": subject,
            "message": commit_msg,
            "diff": diff,
            "queued_at": null,
        }));
    }

    let envelope = serde_json::json!({
        "project_path": project_path,
        "pending_count": commits.len(),
        "commits": commits,
    });
    println!("{}", serde_json::to_string_pretty(&envelope)?);
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_add_topic(
    db: &Db,
    name: &str,
    description: &str,
    domain: &str,
    kind: &str,
    context: Option<&str>,
    commit: Option<&str>,
    score: f64,
) -> Result<()> {
    let kind_enum = node::Kind::from_str(kind);
    let pre_existing = db.get_node(name)?.is_some();
    // Resolve the topic's effective date: commit's author date when --commit is
    // given and the SHA is reachable from cwd; otherwise None (today fallback).
    // Conversation-pass topics omit --commit and so naturally get today.
    let effective_date: Option<chrono::NaiveDate> = commit
        .filter(|s| !s.is_empty())
        .and_then(|sha| {
            let out = std::process::Command::new("git")
                .args(["log", "-1", "--format=%cs", sha])
                .output()
                .ok()?;
            if !out.status.success() { return None; }
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()
        });
    db.add_or_update(
        name,
        score,
        &kind_enum,
        domain,
        description,
        context.unwrap_or(""),
        effective_date,
        &project_repo_name(),
        effective_date,
    )?;
    let repo = project_repo_name();
    if let Some(sha) = commit {
        if !sha.is_empty() {
            db.record_topic_encounter(name, sha, &repo)?;
        }
    } else if !repo.is_empty() {
        // No commit linked but we still want to record cross-project encounters.
        db.record_topic_encounter(name, "", &repo)?;
    }

    // Surface the new recall_now so the skill can report meaningfully.
    let (r, m, recall) = db.get_node(name)?
        .map(|n| db.node_recall(&n))
        .unwrap_or((1.0, 0.5, 0.5));

    let action = if pre_existing { "merged" } else { "created" };
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "topic": name,
        "action": action,
        "domain": domain,
        "kind": kind,
        "retrievability": r,
        "mastery": m,
        "recall_now": recall,
    }))?);
    Ok(())
}

fn emit_due_json(
    db: &Db,
    limit: usize,
    domain: Option<&str>,
    repo: Option<&str>,
) -> Result<()> {
    // Rank by recall_now ascending (lowest first = most urgent to drill).
    let mut scored: Vec<(f64, node::Node)> = db.all_nodes()?
        .into_iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| matches_domain_and_repo(n, domain, repo))
        .map(|n| {
            let (_, _, recall) = db.node_recall(&n);
            (recall, n)
        })
        .collect();
    scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(limit);
    let value: Vec<serde_json::Value> = scored.iter().map(|(_, n)| node_to_json(db, n)).collect();
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn emit_topic_json(db: &Db, name: &str) -> Result<()> {
    let nodes = db.all_nodes()?;
    let q = name.to_lowercase();
    let matches: Vec<&node::Node> = nodes
        .iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| n.topic.to_lowercase().contains(&q) || n.id == name)
        .collect();
    if matches.is_empty() {
        anyhow::bail!("no topic matching '{name}'");
    }
    if matches.len() > 1 {
        let names: Vec<&str> = matches.iter().map(|n| n.topic.as_str()).collect();
        anyhow::bail!("ambiguous: {} topics match '{name}': {}", names.len(), names.join(", "));
    }
    let n = matches[0];
    let mut value = node_to_json(db, n);
    let reviews = db.get_reviews(&n.id).unwrap_or_default();
    value["recent_reviews"] = serde_json::json!(reviews.iter().rev().take(5).map(|r| {
        serde_json::json!({
            "reviewed_at": r.reviewed_at,
            "question": r.question,
            "answer": r.answer,
            "feedback": r.feedback,
            "score": r.score,
        })
    }).collect::<Vec<_>>());
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn run_record_review(
    db: &Db,
    topic_query: &str,
    score: f64,
    question: Option<&str>,
    answer: Option<&str>,
    feedback: Option<&str>,
) -> Result<()> {
    if !(0.0..=1.0).contains(&score) {
        anyhow::bail!("score must be in [0, 1] (got {score})");
    }
    let nodes = db.all_nodes()?;
    let q = topic_query.to_lowercase();
    let matches: Vec<&node::Node> = nodes
        .iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| n.id == topic_query || n.topic.to_lowercase().contains(&q))
        .collect();
    if matches.is_empty() {
        anyhow::bail!("no topic matching '{topic_query}'");
    }
    if matches.len() > 1 {
        let names: Vec<&str> = matches.iter().map(|n| n.topic.as_str()).collect();
        anyhow::bail!("ambiguous: {} topics match '{topic_query}': {}", names.len(), names.join(", "));
    }
    let n = matches[0];
    let q_text = question.unwrap_or("");
    let a_text = answer.unwrap_or("");
    let f_text = feedback.unwrap_or("");
    let new_r = db.record_quiz_review_full(&n.id, score, q_text, a_text, f_text)?;
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "topic": n.topic,
        "score": score,
        "new_retrievability": new_r,
        "review_count": n.review_count + 1,
    }))?);
    Ok(())
}

fn run_add_question(db: &Db, topic_query: &str, question: &str, answer: &str, clue: &str) -> Result<()> {
    let nodes = db.all_nodes()?;
    let q = topic_query.to_lowercase();
    let matches: Vec<&node::Node> = nodes
        .iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| n.id == topic_query || n.topic.to_lowercase().contains(&q))
        .collect();
    if matches.is_empty() {
        anyhow::bail!("no topic matching '{topic_query}'");
    }
    // If substring matched multiple, prefer an EXACT (case-insensitive) topic
    // name match — that's the natural disambiguator when one topic name is a
    // prefix/substring of another (e.g. "CLI" vs "CLI Enhancements").
    let n = if matches.len() > 1 {
        let exact: Vec<&&node::Node> = matches.iter().filter(|n| n.topic.to_lowercase() == q).collect();
        if exact.len() == 1 {
            exact[0]
        } else {
            let names: Vec<&str> = matches.iter().map(|n| n.topic.as_str()).collect();
            anyhow::bail!("ambiguous: {} topics match '{topic_query}': {}", names.len(), names.join(", "));
        }
    } else {
        matches[0]
    };
    let item = node::QuestionBankItem {
        question: question.trim().to_string(),
        answer: answer.trim().to_string(),
        clue: clue.trim().to_string(),
        asked_count: 0,
    };
    let added = db.append_question(&n.topic, item)?;
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "topic": n.topic,
        "added": added,
        "reason": if added { "appended" } else { "duplicate question text — skipped" },
    }))?);
    Ok(())
}

fn run_add_edge(
    db: &Db,
    source_query: &str,
    target_query: &str,
    kind_str: &str,
    description: &str,
    strength: f64,
) -> Result<()> {
    // Resolve a topic-name query → Node, with the same exact/substring semantics
    // as run_add_question.
    let resolve = |query: &str| -> Result<node::Node> {
        let nodes = db.all_nodes()?;
        let q = query.to_lowercase();
        let matches: Vec<&node::Node> = nodes
            .iter()
            .filter(|n| !n.kind.is_domain())
            .filter(|n| n.id == query || n.topic.to_lowercase().contains(&q))
            .collect();
        if matches.is_empty() {
            anyhow::bail!("no topic matching '{query}'");
        }
        if matches.len() > 1 {
            let exact: Vec<&&node::Node> = matches.iter().filter(|n| n.topic.to_lowercase() == q).collect();
            if exact.len() == 1 {
                return Ok((*exact[0]).clone());
            }
            let names: Vec<&str> = matches.iter().map(|n| n.topic.as_str()).collect();
            anyhow::bail!("ambiguous: {} topics match '{query}': {}", names.len(), names.join(", "));
        }
        Ok(matches[0].clone())
    };

    let source = resolve(source_query)?;
    let target = resolve(target_query)?;
    if source.id == target.id {
        anyhow::bail!("source and target are the same topic");
    }

    let kind = db::EdgeKind::from_str(kind_str);
    let already = db.edge_exists(&source.id, &target.id, &kind).unwrap_or(false);
    if already {
        println!("{}", serde_json::to_string_pretty(&serde_json::json!({
            "source": source.topic,
            "target": target.topic,
            "kind": kind.as_str(),
            "added": false,
            "reason": "edge already exists in this direction (or its reverse)",
        }))?);
        return Ok(());
    }

    let edge_id = format!("{}-{}-{}", source.id, target.id, kind.as_str());
    let strength = strength.clamp(0.0, 1.0);
    db.insert_edge(&db::Edge {
        id: edge_id,
        source_id: source.id.clone(),
        target_id: target.id.clone(),
        kind,
        description: description.trim().to_string(),
        strength,
        created_at: chrono::Local::now().date_naive().to_string(),
        last_fired: None,
        last_fired_session: None,
    })?;

    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "source": source.topic,
        "target": target.topic,
        "kind": kind_str,
        "added": true,
    }))?);
    Ok(())
}

fn run_delete_topic(db: &Db, topic_query: &str) -> Result<()> {
    let nodes = db.all_nodes()?;
    let q = topic_query.to_lowercase();
    let matches: Vec<&node::Node> = nodes
        .iter()
        .filter(|n| !n.kind.is_domain())
        .filter(|n| n.id == topic_query || n.topic.to_lowercase().contains(&q))
        .collect();
    if matches.is_empty() {
        anyhow::bail!("no topic matching '{topic_query}'");
    }
    if matches.len() > 1 {
        let names: Vec<&str> = matches.iter().map(|n| n.topic.as_str()).collect();
        anyhow::bail!("ambiguous: {} topics match '{topic_query}': {}", names.len(), names.join(", "));
    }
    let n = matches[0];
    let deleted = db.delete_node_by_topic(&n.topic)?;
    if deleted {
        obsidian::delete_node(&n.id, &n.domain, &db.pkg_dir);
    }
    println!("{}", serde_json::to_string_pretty(&serde_json::json!({
        "topic": n.topic,
        "deleted": deleted,
    }))?);
    Ok(())
}

// ── universal agent skill installer ──────────────────────────────────────────

const SKILL_CHECKPOINT: &str = include_str!("../skills/rocky-checkpoint/SKILL.md");
const SKILL_QUIZ: &str = include_str!("../skills/rocky-quiz/SKILL.md");
const SKILL_PROMPTIQ_RESCORE: &str = include_str!("../skills/rocky-promptiq/SKILL.md");
const SKILL_BACKFILL: &str = include_str!("../skills/rocky-backfill/SKILL.md");
/// Umbrella skill that calls rocky-checkpoint then rocky-promptiq in
/// sequence. The recommended default for an interactive end-of-session
/// review; CI should still invoke the underlying skills directly so
/// failures stay isolated to their own queue.
const SKILL_REVIEW: &str = include_str!("../skills/rocky-review/SKILL.md");

const ALL_SKILLS: &[(&str, &str)] = &[
    ("rocky-checkpoint", SKILL_CHECKPOINT),
    ("rocky-quiz", SKILL_QUIZ),
    ("rocky-promptiq", SKILL_PROMPTIQ_RESCORE),
    ("rocky-backfill", SKILL_BACKFILL),
    ("rocky-review", SKILL_REVIEW),
];

fn detect_skill_target_dirs(workspace: bool, force_opencode: bool) -> Result<Vec<(String, std::path::PathBuf)>> {
    let home = dirs::home_dir().context("could not resolve home directory")?;
    let mut targets: Vec<(String, std::path::PathBuf)> = Vec::new();

    // 1. Antigravity / AGY (~/.gemini/config/skills)
    let gemini_dir = home.join(".gemini");
    if gemini_dir.exists() {
        targets.push(("agy".into(), gemini_dir.join("config").join("skills")));
    }

    // 2. Claude Code (~/.claude/skills)
    let claude_dir = home.join(".claude");
    if claude_dir.exists() {
        targets.push(("claude".into(), claude_dir.join("skills")));
    }

    // 3. OpenCode (~/.config/opencode/skills)
    let opencode_dir = home.join(".config").join("opencode");
    if opencode_dir.exists() || force_opencode {
        targets.push(("opencode".into(), opencode_dir.join("skills")));
    }

    // Fallback: if no global agent directory exists yet and workspace wasn't the only target,
    // default to ~/.claude/skills and ~/.gemini/config/skills so skills are ready.
    if targets.is_empty() && !workspace {
        targets.push(("claude".into(), claude_dir.join("skills")));
        targets.push(("agy".into(), gemini_dir.join("config").join("skills")));
    }

    // 4. Workspace-local (.agents/skills in repo root)
    let root = local_log::repo_root();
    if workspace || root.join(".agents").exists() {
        targets.push(("workspace".into(), root.join(".agents").join("skills")));
    }

    Ok(targets)
}

fn install_universal_skills(workspace: bool, force_opencode: bool) -> Result<Vec<(bool, String)>> {
    let targets = detect_skill_target_dirs(workspace, force_opencode)?;
    let mut out = Vec::new();
    for (agent_label, base) in targets {
        std::fs::create_dir_all(&base)?;
        for (name, body) in ALL_SKILLS {
            let dir = base.join(name);
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("SKILL.md");
            std::fs::write(&path, body)?;
            out.push((
                true,
                format!("installed skill ({agent_label}): {name} → {}", path.display()),
            ));
        }
    }
    Ok(out)
}

fn uninstall_universal_skills(workspace: bool, force_opencode: bool) -> Result<Vec<(bool, String)>> {
    let targets = detect_skill_target_dirs(workspace, force_opencode)?;
    let mut out = Vec::new();
    for (agent_label, base) in targets {
        for (name, _) in ALL_SKILLS {
            let dir = base.join(name);
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
                out.push((true, format!("removed skill ({agent_label}): {name}")));
            } else {
                out.push((false, format!("skill not present ({agent_label}): {name}")));
            }
        }
    }
    Ok(out)
}

// ── post-commit queue command ────────────────────────────────────────────────

fn run_feedback() -> Result<()> {
    let path = config::feedback_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if !path.exists() {
        std::fs::write(
            &path,
            "# Rocky Feedback\n\n_What's working, what isn't, and what you wish it did. Each entry is just a Markdown bullet — keep it raw, no need to be polished._\n\n",
        )?;
    }
    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .unwrap_or_else(|_| "nano".into());
    println!("  Opening {} in {} …", path.display().to_string().dimmed(), editor.dimmed());
    let mut parts = editor.split_whitespace();
    let bin = parts.next().unwrap_or("nano");
    let status = std::process::Command::new(bin)
        .args(parts)
        .arg(&path)
        .status()?;
    if !status.success() {
        eprintln!("  {} editor exited with non-zero status", "!".truecolor(239, 159, 39));
    } else {
        println!("  {} feedback saved to {}", "✓".truecolor(29, 158, 117), path.display());
    }
    Ok(())
}

fn run_post_commit(db: &Db) -> Result<()> {
    let project_path = project_path_str()?;

    let sha = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let commit_msg = std::process::Command::new("git")
        .args(["log", "-1", "--pretty=%B"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let diff = std::process::Command::new("git")
        .args(["show", "--stat", "--patch", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();

    if sha.is_empty() || diff.is_empty() {
        return Ok(());
    }

    db.queue_pending_diff(&project_path, &sha, &commit_msg, &diff)?;
    db.bump_commits_since_explore(&project_path).ok();
    Ok(())
}

// ── helpers ───────────────────────────────────────────────────────────────────

/// Check if adding this topic crossed a milestone and print Rocky's reaction.
fn print_milestone(db: &Db, p: &personality::Personality, _topic: &str) {
    if let Ok((_, known, _, _)) = db.summary() {
        if let Some(msg) = p.milestone(known) {
            p.print_rocky(true);
            println!("   {msg}");
        }
    }
}

/// Save a topic to the local project queue (.rocky) without writing to the global PKG.
/// Best-effort — silently ignored if not in a hooked project.
fn run_sync(db: &Db, cfg: &Config, init: Option<Option<String>>, push: bool, status: bool) -> Result<()> {
    use colored::Colorize;
    let rocky_dir = &cfg.rocky_dir;

    if status {
        println!("  {}", sync::status_summary(rocky_dir));
        let ahead = sync::commits_ahead(rocky_dir, &cfg.sync.remote, &cfg.sync.branch);
        if ahead > 0 {
            println!("  {} commit{} ahead of {}/{}", ahead, if ahead == 1 { "" } else { "s" }, cfg.sync.remote, cfg.sync.branch);
        }
        return Ok(());
    }

    if let Some(remote_url) = init {
        let newly_created = sync::ensure_repo(rocky_dir)?;
        if newly_created {
            println!("  {} Initialised git repo at {}", "✓".truecolor(29, 158, 117), rocky_dir.display());
        } else {
            println!("  {} Git repo already exists", "✓".truecolor(29, 158, 117));
        }
        if let Some(url) = remote_url {
            sync::set_remote(rocky_dir, &cfg.sync.remote, &url)?;
            println!("  {} Remote '{}' set to {url}", "✓".truecolor(29, 158, 117), cfg.sync.remote);
            println!("  {}", "Run `rocky sync --push` to push your PKG.".dimmed());
        } else {
            println!("  {}", format!("Add a remote: rocky sync --init <url>  or  git -C {} remote add origin <url>", rocky_dir.display()).dimmed());
        }
        return Ok(());
    }

    if !sync::is_git_repo(rocky_dir) {
        println!("  {} Vault is not a git repo — run `rocky sync --init` first.", "✗".truecolor(226, 75, 74));
        return Ok(());
    }

    // Write pkg.json then commit
    let nodes = db.all_nodes()?;
    let edges = db.get_all_edges().unwrap_or_default();
    obsidian::write_all(db, &nodes, &edges, &cfg.pkg_dir)?;
    db.export_pkg_json(&cfg.pkg_dir.join("pkg.json"))?;

    let msg = build_commit_message(db);
    match sync::commit(rocky_dir, &msg)? {
        true  => println!("  {} {msg}", "✓".truecolor(29, 158, 117)),
        false => println!("  {} Nothing changed since last commit.", "·".dimmed()),
    }

    if push {
        sync::push(rocky_dir, &cfg.sync.remote, &cfg.sync.branch)?;
        sync::reset_push_counter(db)?;
        println!("  {} Pushed to {}/{}", "✓".truecolor(29, 158, 117), cfg.sync.remote, cfg.sync.branch);
    }

    Ok(())
}

fn run_classify(db: &Db, teacher: &Teacher) -> Result<()> {
    // ── Step 1: Assign domains to any undomained nodes ────────────────────────
    let undomained = db.undomained_nodes()?;
    if !undomained.is_empty() {
        println!("  Classifying {} topic{} into domains...", undomained.len(), if undomained.len() == 1 { "" } else { "s" });
        let pairs: Vec<(String, String)> = undomained.iter()
            .map(|n| (n.topic.clone(), n.description.clone()))
            .collect();
        let results = teacher.classify_domains(&pairs)?;
        for (topic, domain) in &results {
            let node_id = Db::node_id_static(topic);
            db.set_domain(&node_id, domain)?;
            println!("  {} {} → {}", "✓".truecolor(29, 158, 117), topic, domain.truecolor(6, 182, 212));
        }
    } else {
        println!("  {} All topics already have a domain.", "✓".truecolor(29, 158, 117));
    }

    // ── Step 2: Ensure taxonomy skeleton exists ───────────────────────────────
    db.ensure_taxonomy_skeleton()?;

    // ── Step 3: Link all nodes to their domain skeleton node ─────────────────
    let linked = link_all_to_taxonomy(db)?;
    if linked > 0 {
        println!("  {} Linked {} topic{} to taxonomy skeleton.", "✓".truecolor(29, 158, 117), linked, if linked == 1 { "" } else { "s" });
    } else {
        println!("  {} All topics already linked to taxonomy.", "✓".truecolor(29, 158, 117));
    }

    if !undomained.is_empty() {
        println!("  {} Run `rocky export` to update PKG files.", "·".dimmed());
    }
    Ok(())
}

fn link_all_to_taxonomy(db: &Db) -> Result<usize> {
    use db::{Edge, EdgeKind};

    let nodes = db.all_nodes()?;
    let mut linked = 0;

    for node in nodes.iter().filter(|n| !n.kind.is_domain() && !n.domain.is_empty()) {
        let domain_node = match db.get_node(&node.domain)? {
            Some(n) if n.kind.is_domain() => n,
            _ => continue,
        };

        let kind = EdgeKind::PartOf;
        if db.edge_exists(&node.id, &domain_node.id, &kind).unwrap_or(true) {
            continue;
        }

        let edge_id = format!("{}-{}-part_of", node.id, domain_node.id);
        db.insert_edge(&Edge {
            id: edge_id,
            source_id: node.id.clone(),
            target_id: domain_node.id.clone(),
            kind,
            description: format!("{} is a topic within the {} domain.", node.topic, node.domain),
            strength: 1.0,
            created_at: chrono::Local::now().naive_local().to_string(),
            last_fired: None,
            last_fired_session: None,
        })?;
        linked += 1;
    }

    Ok(linked)
}

/// Auto-sync after a session: export PKG, write pkg.json, commit if configured.
fn auto_sync(db: &Db, cfg: &Config) {
    if !cfg.sync.enabled || !cfg.sync.auto_commit { return; }
    if !sync::is_git_repo(&cfg.rocky_dir) { return; }

    let nodes = match db.all_nodes() { Ok(n) => n, Err(_) => return };
    let edges = db.get_all_edges().unwrap_or_default();
    obsidian::write_all(db, &nodes, &edges, &cfg.pkg_dir).ok();
    db.export_pkg_json(&cfg.pkg_dir.join("pkg.json")).ok();

    let msg = build_commit_message(db);
    match sync::commit(&cfg.rocky_dir, &msg) {
        Ok(true) => {
            if cfg.sync.commit_visible {
                println!("  {} {}", "✓".truecolor(29, 158, 117), msg);
            }
            sync::increment_sessions_since_push(db).ok();
        }
        Ok(false) => {} // nothing to commit
        Err(_) => {}    // best-effort
    }

    // Push reminder
    if let Some(reminder) = sync::push_reminder(db, &cfg.sync) {
        println!("  {}", reminder.truecolor(239, 159, 39));
    }
}

fn build_commit_message(db: &Db) -> String {
    let (total, known, _, _) = db.summary().unwrap_or((0, 0, 0, 0));
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    format!("Rocky: {known}/{total} known — {date}")
}

fn queue_for_later(topic: &str, kind: &str, description: &str, context: &str) {
    if let Some(log) = local_log::LocalLog::open_if_configured() {
        log.queue_topic(topic, kind, description, context).ok();
    }
}

// ── project / repo helpers ────────────────────────────────────────────────────

/// Derive a short repo name from the git remote URL or fall back to the top-level dir name.
fn detect_repo_name() -> String {
    use std::process::Command;
    if let Ok(out) = Command::new("git").args(["remote", "get-url", "origin"]).output() {
        if out.status.success() {
            let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let name = url.trim_end_matches(".git")
                .rsplit('/')
                .next()
                .or_else(|| url.trim_end_matches(".git").rsplit(':').next()
                    .and_then(|s| s.split('/').next_back()))
                .unwrap_or("")
                .to_string();
            if !name.is_empty() { return name; }
        }
    }
    if let Ok(out) = Command::new("git").args(["rev-parse", "--show-toplevel"]).output() {
        if out.status.success() {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if let Some(name) = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()) {
                return name.to_string();
            }
        }
    }
    std::env::current_dir()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "unknown".to_string())
}

/// Get the date of a specific commit SHA.
fn commit_date(sha: &str) -> Option<chrono::NaiveDate> {
    use std::process::Command;
    let out = Command::new("git").args(["log", "-1", "--date=short", "--format=%ad", sha]).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()
}

/// Get the date of the HEAD commit.
fn head_commit_date() -> Option<chrono::NaiveDate> {
    commit_date("HEAD")
}

/// Load the project summary from cache, regenerating if the README has changed.
/// Cached in `<rocky_dir>/summaries/<repo>.txt`.
fn load_or_create_project_summary(
    rocky_dir: &std::path::Path,
    repo: &str,
    teacher: &teacher::Teacher,
) -> String {
    let summaries_dir = rocky_dir.join("summaries");
    let _ = std::fs::create_dir_all(&summaries_dir);
    let summary_path = summaries_dir.join(format!("{repo}.txt"));
    let hash_path    = summaries_dir.join(format!("{repo}.hash"));

    let readme = std::fs::read_to_string("README.md")
        .or_else(|_| std::fs::read_to_string("README"))
        .or_else(|_| std::fs::read_to_string("readme.md"))
        .unwrap_or_default();

    if readme.is_empty() {
        return std::fs::read_to_string(&summary_path).unwrap_or_default();
    }

    let fingerprint = format!("{}:{}", readme.len(), safe_prefix(&readme, 100));
    let cached_hash = std::fs::read_to_string(&hash_path).unwrap_or_default();

    if cached_hash.trim() == fingerprint.trim() {
        if let Ok(s) = std::fs::read_to_string(&summary_path) {
            if !s.trim().is_empty() { return s; }
        }
    }

    match teacher.summarize_readme(&readme) {
        Ok(summary) => {
            let _ = std::fs::write(&summary_path, &summary);
            let _ = std::fs::write(&hash_path, fingerprint);
            summary
        }
        Err(_) => std::fs::read_to_string(&summary_path).unwrap_or_default(),
    }
}

fn print_header() {
    // ROCKY in ANSI Shadow block letters — matches the README cover and the
    // docs masthead so the brand reads consistently across every surface.
    let banner = r#"
██████╗  ██████╗  ██████╗██╗  ██╗██╗   ██╗
██╔══██╗██╔═══██╗██╔════╝██║ ██╔╝╚██╗ ██╔╝
██████╔╝██║   ██║██║     █████╔╝  ╚████╔╝
██╔══██╗██║   ██║██║     ██╔═██╗   ╚██╔╝
██║  ██║╚██████╔╝╚██████╗██║  ██╗   ██║
╚═╝  ╚═╝ ╚═════╝  ╚═════╝╚═╝  ╚═╝   ╚═╝
"#;
    println!("{}", banner.truecolor(239, 159, 39));
    println!("  {}", "Personal Knowledge Graph".bold());
    println!("{}", " ──────────────────────────────────────".dimmed());
}

fn is_hotfix(msg: &str) -> bool {
    let lower = msg.trim().to_lowercase();
    lower.starts_with("fix")
        || lower.starts_with("hotfix")
        || lower.starts_with("bugfix")
        || lower.starts_with("patch")
        || lower.starts_with("[hotfix]")
}

/// Pick the bank entry that has been asked the fewest times.
/// Returns the index and a reference for borrowing convenience.
fn pick_least_asked(
    bank: &[crate::node::QuestionBankItem],
) -> Option<(usize, &crate::node::QuestionBankItem)> {
    bank.iter()
        .enumerate()
        .min_by_key(|(_, q)| q.asked_count)
}

// ── Voice CLI helper ──────────────────────────────────────────────────────────

/// Read an answer from stdin. In voice mode, recording starts immediately and
/// Enter both stops the mic and submits the transcript; the user can type a
/// command (s/h/c/?/x) or full answer at the override prompt instead.
/// Returns the answer text, or a string starting with `\x00` to signal EOF/skip.
fn read_answer_cli(cli_voice: Option<&voice::CliVoice>) -> Result<String> {
    if let Some(v) = cli_voice {
        match v.record_and_transcribe() {
            Ok(transcript) if !transcript.is_empty() => {
                println!("{}", format!("   Heard: \"{}\"", transcript).truecolor(167, 139, 250));
                println!("{}", "   [Enter] to submit  ·  type a command or full answer to override:".dimmed());
                print!("   > ");
                io::stdout().flush()?;
                let mut confirm = String::new();
                match io::stdin().read_line(&mut confirm) {
                    Err(_) | Ok(0) => return Ok("\x00eof".into()),
                    Ok(_) => {}
                }
                let override_text = confirm.trim().to_string();
                return Ok(if override_text.is_empty() { transcript } else { override_text });
            }
            Ok(_) => {
                println!("{}", "   (Nothing heard — type your answer or [Enter] to skip.)".dimmed());
                print!("   > ");
                io::stdout().flush()?;
                let mut line = String::new();
                match io::stdin().read_line(&mut line) {
                    Err(_) | Ok(0) => return Ok("\x00eof".into()),
                    Ok(_) => {}
                }
                return Ok(line.trim().to_string());
            }
            Err(e) => {
                println!("{}", format!("   Recording failed: {e} — type your answer instead:").truecolor(226, 75, 74));
                print!("   > ");
                io::stdout().flush()?;
                let mut fallback = String::new();
                match io::stdin().read_line(&mut fallback) {
                    Err(_) | Ok(0) => return Ok("\x00eof".into()),
                    Ok(_) => {}
                }
                return Ok(fallback.trim().to_string());
            }
        }
    }

    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Err(_) | Ok(0) => return Ok("\x00eof".into()),
        Ok(_) => {}
    }
    Ok(line.trim().to_string())
}

// ── rocky dedupe ──────────────────────────────────────────────────────────────

/// Word-set Jaccard similarity for two topic name strings.
fn topic_jaccard(a: &str, b: &str) -> f64 {
    let words = |s: &str| -> std::collections::HashSet<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.len() >= 3)
            .map(|w| w.to_lowercase())
            .collect()
    };
    let sa = words(a);
    let sb = words(b);
    if sa.is_empty() || sb.is_empty() {
        return 0.0;
    }
    let intersection = sa.intersection(&sb).count();
    let union = sa.union(&sb).count();
    intersection as f64 / union as f64
}

fn is_candidate_pair(a: &str, b: &str) -> bool {
    if topic_jaccard(a, b) >= 0.5 {
        return true;
    }
    // Substring: one name fully contained in the other
    let an = a.to_lowercase();
    let bn = b.to_lowercase();
    an.contains(bn.as_str()) || bn.contains(an.as_str())
}

/// Merge two question banks, deduplicating by question text, capped at 8 items.
fn merge_question_banks(
    primary: &[crate::node::QuestionBankItem],
    secondary: &[crate::node::QuestionBankItem],
) -> Vec<crate::node::QuestionBankItem> {
    let mut result = primary.to_vec();
    let existing: std::collections::HashSet<String> =
        result.iter().map(|q| q.question.clone()).collect();
    for item in secondary {
        if !existing.contains(&item.question) && result.len() < 8 {
            result.push(item.clone());
        }
    }
    result
}

fn run_dedupe(db: &Db, teacher: &Teacher, dry_run: bool, auto: bool) -> Result<()> {
    print_header();
    if dry_run {
        println!("  {} Dry-run mode — no changes will be written.\n", "~".truecolor(239, 159, 39));
    }
    println!("  {}", "Scanning PKG for duplicate topics...".dimmed());

    let all_nodes: Vec<_> = db.all_nodes()?.into_iter().filter(|n| !n.kind.is_domain()).collect();
    if all_nodes.len() < 2 {
        println!("  {} Not enough topics to scan.", "✗".truecolor(226, 75, 74));
        return Ok(());
    }

    // Build candidate pairs via word-overlap heuristic
    let mut candidates: Vec<(usize, usize)> = Vec::new();
    for i in 0..all_nodes.len() {
        for j in (i + 1)..all_nodes.len() {
            if is_candidate_pair(&all_nodes[i].topic, &all_nodes[j].topic) {
                candidates.push((i, j));
            }
        }
    }

    if candidates.is_empty() {
        println!("  {} No near-duplicate candidates found.", "✓".truecolor(29, 158, 117));
        return Ok(());
    }

    println!(
        "  {} candidate pair{} found.\n",
        candidates.len(),
        if candidates.len() == 1 { "" } else { "s" }
    );

    let mut merged_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut merge_count = 0usize;

    for (i, j) in &candidates {
        let a = &all_nodes[*i];
        let b = &all_nodes[*j];

        if merged_ids.contains(&a.id) || merged_ids.contains(&b.id) {
            continue;
        }

        // Optional LLM pre-filter
        if auto {
            match teacher.is_duplicate_pair(&a.topic, &a.description, &b.topic, &b.description) {
                Ok(false) => continue,
                Err(e) => {
                    eprintln!("  {} LLM check failed for pair ({}, {}): {e}", "!".truecolor(239, 159, 39), a.topic, b.topic);
                }
                Ok(true) => {}
            }
        }

        println!(
            "  ┌─ A: {} {}",
            a.topic.truecolor(6, 182, 212).bold(),
            format!("({})", a.domain).dimmed()
        );
        println!("  │     {}", a.description.dimmed());
        println!("  │");
        println!(
            "  └─ B: {} {}",
            b.topic.truecolor(239, 159, 39).bold(),
            format!("({})", b.domain).dimmed()
        );
        println!("        {}", b.description.dimmed());
        println!();
        println!(
            "  {}",
            "[a] merge → A   [b] merge → B   [m] merge → best name (LLM)   [s] skip   [q] quit".dimmed()
        );
        print!("  > ");
        io::stdout().flush()?;

        let mut line = String::new();
        match io::stdin().read_line(&mut line) {
            Err(_) | Ok(0) => break,
            Ok(_) => {}
        }

        match line.trim().to_lowercase().as_str() {
            "a" => {
                if !dry_run {
                    let merged_bank = merge_question_banks(&a.question_bank, &b.question_bank);
                    db.merge_nodes(&a.id, &b.id)?;
                    if !merged_bank.is_empty() {
                        db.set_question_bank(&a.topic, &merged_bank).ok();
                    }
                }
                println!(
                    "  {} Merged into A: \"{}\"\n",
                    "✓".truecolor(29, 158, 117),
                    a.topic
                );
                merged_ids.insert(b.id.clone());
                merge_count += 1;
            }
            "b" => {
                if !dry_run {
                    let merged_bank = merge_question_banks(&b.question_bank, &a.question_bank);
                    db.merge_nodes(&b.id, &a.id)?;
                    if !merged_bank.is_empty() {
                        db.set_question_bank(&b.topic, &merged_bank).ok();
                    }
                }
                println!(
                    "  {} Merged into B: \"{}\"\n",
                    "✓".truecolor(29, 158, 117),
                    b.topic
                );
                merged_ids.insert(a.id.clone());
                merge_count += 1;
            }
            "m" => {
                // LLM picks the best canonical name + description; user can override
                println!("{}", "  Asking LLM for best canonical name...".dimmed());
                let (suggested_name, suggested_desc) = match teacher.suggest_merge_name(
                    &a.topic, &a.description, &b.topic, &b.description,
                ) {
                    Ok(pair) => pair,
                    Err(e) => {
                        println!("  {} LLM failed: {e} — falling back to A.", "!".truecolor(239, 159, 39));
                        (a.topic.clone(), a.description.clone())
                    }
                };

                println!(
                    "  {} \"{}\"",
                    "LLM suggests:".truecolor(167, 139, 250).bold(),
                    suggested_name.truecolor(167, 139, 250)
                );
                println!("            {}", suggested_desc.dimmed());
                println!("{}", "  Press Enter to accept, or type a custom name:".dimmed());
                print!("  > ");
                io::stdout().flush()?;

                let mut name_line = String::new();
                io::stdin().read_line(&mut name_line)?;
                let final_name = {
                    let typed = name_line.trim();
                    if typed.is_empty() { suggested_name.clone() } else { typed.to_string() }
                };
                let final_desc = suggested_desc.clone();

                if !dry_run {
                    let merged_bank = merge_question_banks(&a.question_bank, &b.question_bank);
                    // Merge B into A, then rename A to the chosen name
                    db.merge_nodes(&a.id, &b.id)?;
                    db.update_topic_name(&a.id, &final_name, &final_desc)?;
                    if !merged_bank.is_empty() {
                        db.set_question_bank(&final_name, &merged_bank).ok();
                    }
                }
                println!(
                    "  {} Merged into: \"{}\"\n",
                    "✓".truecolor(29, 158, 117),
                    final_name
                );
                merged_ids.insert(b.id.clone());
                merge_count += 1;
            }
            "q" => {
                println!("  Quitting.");
                break;
            }
            _ => {
                println!("  Skipped.\n");
            }
        }
    }

    println!(
        "  {} topic{} merged{}.",
        merge_count,
        if merge_count == 1 { "" } else { "s" },
        if dry_run { " (dry-run — nothing written)" } else { "" }
    );
    Ok(())
}

/// If the project context is missing or stale, print a one-line nudge.
/// Stale = > 20 commits since explore OR > 14 days since last_explored_at.
fn nudge_if_context_stale(db: &Db) {
    let project_path = match project_path_str() {
        Ok(p) => p,
        Err(_) => return,
    };
    let ctx = match db.get_project_context(&project_path) {
        Ok(Some(c)) => c,
        Ok(None) => {
            println!(
                "\n  {} {}",
                "·".dimmed(),
                "No project context yet — run  /rocky-checkpoint  or  rocky explore  to ground future questions in real architecture.".dimmed()
            );
            return;
        }
        Err(_) => return,
    };

    let stale_by_commits = ctx.commits_since_explore > 20;
    let stale_by_age = chrono::NaiveDateTime::parse_from_str(&ctx.last_explored_at, "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(&ctx.last_explored_at, "%Y-%m-%d %H:%M:%S"))
        .map(|d| (chrono::Local::now().naive_local() - d).num_days() > 14)
        .unwrap_or(false);

    if stale_by_commits || stale_by_age {
        let reason = if stale_by_commits {
            format!("{} commits since last explore", ctx.commits_since_explore)
        } else {
            "context is over 14 days old".into()
        };
        println!(
            "\n  {} Project context is stale ({}). Run  /rocky-checkpoint  or  rocky explore  to refresh.",
            "!".truecolor(239, 159, 39),
            reason
        );
    }
}

// ── rocky explore ─────────────────────────────────────────────────────────────

const EXPLORE_DOC_FILES: &[&str] = &[
    "AGENTS.md",
    "GEMINI.md",
    "CLAUDE.md",
    "README.md",
    "README",
    "readme.md",
    "ARCHITECTURE.md",
    "architecture.md",
    "DESIGN.md",
    "CONTRIBUTING.md",
];

const EXPLORE_DOC_DIRS: &[&str] = &[
    "docs/decisions",
    "docs/architecture",
    "docs/adr",
    "docs",
    "architecture",
];

const MAX_EXPLORE_FILE_BYTES: u64 = 64 * 1024;
const MAX_EXPLORE_DOCS: usize = 12;

fn show_project_context(db: &Db) -> Result<()> {
    let project_path = project_path_str()?;
    print_header();
    println!("  Project: {}\n", project_path.dimmed());

    let ctx = match db.get_project_context(&project_path)? {
        Some(c) => c,
        None => {
            println!("  No project context stored. Run  /rocky-checkpoint  in your agent or  rocky explore  to generate one.\n");
            return Ok(());
        }
    };

    let div = "─".repeat(60);
    println!("  {}", div.dimmed());
    println!("  {:<22} {}", "Last explored:".dimmed(), ctx.last_explored_at);
    println!("  {:<22} {}", "Commits since:".dimmed(), ctx.commits_since_explore);
    if !ctx.sources.is_empty() {
        println!("  {:<22}", "Sources:".dimmed());
        for s in &ctx.sources {
            println!("    · {s}");
        }
    }
    println!("  {}", div.dimmed());
    println!("\n{}\n", ctx.summary);
    println!("  {}", div.dimmed());
    println!("  {}", "Re-run with  rocky explore --force  or  rocky context --set  to regenerate.".dimmed());
    println!();
    Ok(())
}

fn run_explore(db: &Db, teacher: &Teacher, force: bool, quiet: bool) -> Result<()> {
    let project_path = project_path_str()?;
    let project_name = std::path::Path::new(&project_path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".into());

    if !quiet {
        print_header();
        println!("  Exploring {}...\n", project_path.dimmed());
    }

    if !force {
        if let Ok(Some(existing)) = db.get_project_context(&project_path) {
            let stale = existing.commits_since_explore > 20;
            if !stale {
                if !quiet {
                    println!("  {} Project context already up to date ({} commits since last explore).",
                        "·".dimmed(), existing.commits_since_explore);
                    println!("  {}", "Use --force to refresh anyway.".dimmed());
                }
                return Ok(());
            }
        }
    }

    let docs = collect_project_docs(&std::path::PathBuf::from(&project_path))?;
    if docs.is_empty() && !quiet {
        println!("  {} No documentation files found. Project context will be sparse.", "!".truecolor(239, 159, 39));
    }

    if !quiet && !docs.is_empty() {
        println!("  {} Reading {} documentation file(s):", "·".dimmed(), docs.len());
        for (path, _) in &docs {
            println!("    · {path}");
        }
        println!();
    }

    let commits = recent_commit_messages(30);
    if !quiet {
        println!("  {} Scanned {} recent commit(s).", "·".dimmed(), commits.len());
        println!("  {} Synthesising project context...", "·".dimmed());
    }

    let summary = teacher.summarize_project_docs(&project_name, &docs, &commits)
        .context("project context summarisation failed")?;

    let sources: Vec<String> = docs.iter().map(|(p, _)| p.clone()).collect();
    db.upsert_project_context(&project_path, &summary, &sources)?;

    if !quiet {
        println!("  {} Project context saved.\n", "✓".truecolor(29, 158, 117));
        println!("  {}", "Future quiz questions will be grounded in this summary.".dimmed());
        println!("  {}", "Re-run  rocky explore --force  whenever the project's shape changes.".dimmed());
    }
    Ok(())
}

/// Collect known documentation files from the project, capped to MAX_EXPLORE_DOCS.
fn collect_project_docs(project_root: &std::path::Path) -> Result<Vec<(String, String)>> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut seen: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();

    // Top-level marker files
    for name in EXPLORE_DOC_FILES {
        let path = project_root.join(name);
        if let Ok(canonical) = path.canonicalize() {
            if seen.insert(canonical.clone()) {
                if let Some(content) = read_capped(&path) {
                    found.push((name.to_string(), content));
                    if found.len() >= MAX_EXPLORE_DOCS {
                        return Ok(found);
                    }
                }
            }
        }
    }

    // Walk a few known doc directories (one level deep)
    for dir in EXPLORE_DOC_DIRS {
        let dir_path = project_root.join(dir);
        if !dir_path.is_dir() {
            continue;
        }
        let entries = match std::fs::read_dir(&dir_path) {
            Ok(e) => e,
            Err(_) => continue,
        };
        let mut paths: Vec<std::path::PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
                p.is_file() && (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("txt") || name.starts_with("ADR"))
            })
            .collect();
        paths.sort();
        for path in paths {
            if let Ok(canonical) = path.canonicalize() {
                if !seen.insert(canonical) {
                    continue;
                }
            }
            if let Some(content) = read_capped(&path) {
                let display = path.strip_prefix(project_root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .to_string();
                found.push((display, content));
                if found.len() >= MAX_EXPLORE_DOCS {
                    return Ok(found);
                }
            }
        }
    }

    Ok(found)
}

fn read_capped(path: &std::path::Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_EXPLORE_FILE_BYTES {
        // Read only the first portion to keep prompt size bounded
        let mut f = std::fs::File::open(path).ok()?;
        let mut buf = vec![0u8; MAX_EXPLORE_FILE_BYTES as usize];
        let n = std::io::Read::read(&mut f, &mut buf).ok()?;
        buf.truncate(n);
        // Drop trailing partial UTF-8 sequence
        while !buf.is_empty() && std::str::from_utf8(&buf).is_err() {
            buf.pop();
        }
        return String::from_utf8(buf).ok();
    }
    std::fs::read_to_string(path).ok()
}

fn recent_commit_messages(limit: usize) -> Vec<String> {
    let output = std::process::Command::new("git")
        .args(["log", &format!("-{limit}"), "--pretty=format:%s"])
        .output()
        .ok();
    match output {
        Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|s| s.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod truncate_tests {
    //! Regression tests for the bytes-vs-chars panic that fired during
    //! commit 43d47cf. The diff happened to contain `─` (3 bytes in UTF-8)
    //! at exactly the cut point, and `&s[..MAX_DIFF_CHARS]` panicked because
    //! the byte index landed inside the multi-byte char.
    use super::*;

    #[test]
    fn truncate_diff_handles_multibyte_at_boundary() {
        // ─ is 3 bytes (U+2500 BOX DRAWINGS LIGHT HORIZONTAL).
        // Build a string that puts a `─` straddling the byte cut point so
        // any byte-index slice would split it. Specifically: place enough
        // ASCII so byte_pos = MAX_DIFF_CHARS - 1 lands on the first byte of `─`.
        let prefix_bytes = MAX_DIFF_CHARS - 1;
        let prefix = "a".repeat(prefix_bytes);
        let payload = format!("{prefix}─tail");
        // Sanity: the diff is longer than the cap, so we'll actually truncate.
        assert!(payload.chars().count() > MAX_DIFF_CHARS);
        // Should NOT panic. The fix uses char_indices to find a real boundary.
        let out = truncate_diff(&payload);
        assert!(out.contains("truncated"));
    }

    #[test]
    fn truncate_diff_short_input_passthrough() {
        let s = "small diff with multibyte ─ chars";
        assert_eq!(truncate_diff(s), s);
    }

    #[test]
    fn truncate_to_handles_multibyte_at_boundary() {
        // Same shape as above for the `truncate_to` helper used by backfill.
        let prefix = "x".repeat(99);
        let payload = format!("{prefix}─tail");
        // Should not panic at max_chars=100 (which would land on the `─`).
        let out = truncate_to(&payload, 100);
        assert!(out.contains("truncated"));
    }

    #[test]
    fn truncate_to_short_input_passthrough() {
        let s = "row1\nrow2\nrow3";
        assert_eq!(truncate_to(s, 100), s);
    }
}

