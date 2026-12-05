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

pub(crate) fn show_stats(db: &Db, cfg: &Config, p: &personality::Personality) -> Result<()> {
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
    print_version_mismatch_warnings();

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

pub(crate) fn parse_since_days(since: &str) -> Option<i64> {
    match since.trim().to_lowercase().as_str() {
        "today"     => Some(0),
        "yesterday" => Some(1),
        "week"      => Some(7),
        "month"     => Some(30),
        other => other.strip_suffix('d').unwrap_or(other).parse::<i64>().ok(),
    }
}

pub(crate) fn matches_domain_and_repo(n: &node::Node, domain: Option<&str>, repo: Option<&str>) -> bool {
    if let Some(d) = domain
        && !n.domain.eq_ignore_ascii_case(d.trim()) {
            return false;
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

pub(crate) fn list_topics(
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

pub(crate) fn inspect_topic(db: &Db, query: &str) -> Result<()> {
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

pub(crate) fn show_edges(db: &Db, stats: bool) -> Result<()> {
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


pub(crate) fn delete_topics(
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


pub(crate) fn node_to_json(db: &Db, n: &node::Node) -> serde_json::Value {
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

pub(crate) fn emit_topics_json(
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

pub(crate) fn emit_project_context_json(db: &Db) -> Result<()> {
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

pub(crate) fn set_project_context_json(db: &Db, summary: &str, sources: &[String]) -> Result<()> {
    let project_path = project_path_str()?;
    db.upsert_project_context(&project_path, summary.trim(), sources)?;
    emit_project_context_json(db)
}

pub(crate) fn emit_checkpoint_diff_json(db: &Db) -> Result<()> {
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

pub(crate) fn run_checkpoint_mark(db: &Db, up_to_id: Option<i64>) -> Result<()> {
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
pub(crate) fn emit_checkpoint_history_json(limit: usize, all_authors: bool) -> Result<()> {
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
pub(crate) fn run_add_topic(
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

pub(crate) fn emit_due_json(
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

pub(crate) fn emit_topic_json(db: &Db, name: &str) -> Result<()> {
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

pub(crate) fn run_record_review(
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

pub(crate) fn run_add_question(db: &Db, topic_query: &str, question: &str, answer: &str, clue: &str) -> Result<()> {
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

pub(crate) fn run_add_edge(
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

pub(crate) fn run_delete_topic(db: &Db, topic_query: &str) -> Result<()> {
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

