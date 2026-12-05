#![allow(unused_imports)]
pub mod ingest;
pub mod ops;
pub mod quiz;
pub mod topics;

use std::io::{self, Read as _, Write as _};

use anyhow::{Context, Result};
use colored::Colorize;

use crate::{
    cli::{CheckpointAction, Cli, Cmd, HookTarget},
    config::{self, Config},
    db::{self, Db},
    fsrs,
    git::{
        commit_date, detect_repo_name, head_commit_date, project_path_str, project_repo_name,
        read_diff, recent_commit_messages, safe_prefix, truncate_diff, MAX_DIFF_CHARS,
    },
    hooks::{install_agent_hook, install_git_hook, uninstall_agent_hook, uninstall_git_hook},
    local_log,
    node::{self, Kind},
    obsidian, personality, promptiq, server,
    session::Session,
    skills::{install_universal_skills, uninstall_universal_skills},
    sync,
    teacher::{self, Difficulty, Teacher, TopicInfo},
    voice,
};

pub(crate) use ingest::*;
pub(crate) use ops::*;
pub(crate) use quiz::*;
pub(crate) use topics::*;

pub fn run(cli: Cli) -> Result<()> {
    dotenvy::dotenv().ok();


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
            print_version_mismatch_warnings();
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
            if cfg.promptiq.feedback == "immediate"
                && let Some(score) = promptiq::heuristic_score(trimmed) {
                    let critique = promptiq::heuristic_top_issue(trimmed, &score);
                    eprintln!("[PromptIQ {}] {}{}",
                        score.total,
                        if critique.is_empty() { "" } else { "· " },
                        critique);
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

pub(crate) fn make_teacher(cfg: &Config) -> Result<Teacher> {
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


pub(crate) fn truncate_to(s: &str, max_chars: usize) -> String {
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


pub(crate) fn print_header() {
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


pub(crate) fn nudge_if_context_stale(db: &Db) {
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

pub(crate) fn print_version_mismatch_warnings() {
    let mut warnings = Vec::new();
    if let Some(w) = crate::hooks::check_git_hook_version() {
        warnings.push(w);
    }
    warnings.extend(crate::skills::check_skills_version_mismatches());
    for w in warnings {
        println!("  {} {w}", "!".truecolor(239, 159, 39));
    }
}

// ── rocky explore ─────────────────────────────────────────────────────────────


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

