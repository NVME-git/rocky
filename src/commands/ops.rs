#![allow(unused_imports)]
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

use super::*;

pub(crate) fn run_export(db: &Db, cfg: &Config) -> Result<()> {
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

pub(crate) fn detect_agent_source(source_override: Option<&str>) -> String {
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

pub(crate) fn run_hook(source_override: Option<&str>) -> Result<()> {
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

    if let Some(prompt) = prompt_opt
        && !prompt.is_empty() {
            // Per-project log (legacy, feeds `rocky logs`).
            if let Some(log) = local_log::LocalLog::open_if_configured() {
                log.log_prompt(&prompt).ok();
            }
            // Global PromptIQ log (canonical store, feeds /api/prompt-iq).
            let project = local_log::repo_root().to_string_lossy().to_string();
            let source = detect_agent_source(source_override);
            let _ = promptiq::log_prompt(&prompt, &source, &project);
        }
    Ok(())
}

pub(crate) fn run_queue() -> Result<()> {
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

pub(crate) fn run_logs() -> Result<()> {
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


pub(crate) fn run_feedback() -> Result<()> {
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


pub(crate) fn run_sync(db: &Db, cfg: &Config, init: Option<Option<String>>, push: bool, status: bool) -> Result<()> {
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


pub(crate) fn auto_sync(db: &Db, cfg: &Config) {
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

pub(crate) fn build_commit_message(db: &Db) -> String {
    let (total, known, _, _) = db.summary().unwrap_or((0, 0, 0, 0));
    let date = chrono::Local::now().format("%Y-%m-%d").to_string();
    format!("Rocky: {known}/{total} known — {date}")
}

