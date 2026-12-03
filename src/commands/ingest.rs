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

pub(crate) const MAX_BACKFILL_DIFF_CHARS: usize = 6_000;
// Pause between commits to avoid overwhelming a local Ollama instance
pub(crate) const BACKFILL_COMMIT_DELAY_MS: u64 = 1_000;
// Pause between edge-generation calls after all nodes are added
pub(crate) const BACKFILL_EDGE_DELAY_MS: u64 = 800;

pub(crate) fn run_backfill(db: &Db, teacher: &Teacher, cfg: &Config, all_authors: bool, limit: Option<usize>, fill_clues: bool, fill_question_bank: bool) -> Result<()> {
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


pub(crate) fn generate_edges_for_new_nodes(db: &Db, teacher: &Teacher, new_topics: &[(String, String)], delay_ms: u64) {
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
        if let Ok(Some(topic_node)) = db.get_node(topic)
            && !topic_node.domain.is_empty()
                && let Ok(Some(domain_node)) = db.get_node(&topic_node.domain)
                    && domain_node.kind.is_domain() {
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


#[allow(clippy::too_many_arguments)]
pub(crate) fn run_diff(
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


pub(crate) fn run_post_commit(db: &Db) -> Result<()> {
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

pub(crate) fn run_classify(db: &Db, teacher: &Teacher) -> Result<()> {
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

pub(crate) fn link_all_to_taxonomy(db: &Db) -> Result<usize> {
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

pub(crate) fn queue_for_later(topic: &str, kind: &str, description: &str, context: &str) {
    if let Some(log) = local_log::LocalLog::open_if_configured() {
        log.queue_topic(topic, kind, description, context).ok();
    }
}

// ── project / repo helpers ────────────────────────────────────────────────────

/// Derive a short repo name from the git remote URL or fall back to the top-level dir name.
pub(crate) fn load_or_create_project_summary(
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

    if cached_hash.trim() == fingerprint.trim()
        && let Ok(s) = std::fs::read_to_string(&summary_path)
            && !s.trim().is_empty() { return s; }

    match teacher.summarize_readme(&readme) {
        Ok(summary) => {
            let _ = std::fs::write(&summary_path, &summary);
            let _ = std::fs::write(&hash_path, fingerprint);
            summary
        }
        Err(_) => std::fs::read_to_string(&summary_path).unwrap_or_default(),
    }
}


pub(crate) fn is_hotfix(msg: &str) -> bool {
    let lower = msg.trim().to_lowercase();
    lower.starts_with("fix")
        || lower.starts_with("hotfix")
        || lower.starts_with("bugfix")
        || lower.starts_with("patch")
        || lower.starts_with("[hotfix]")
}

/// Pick the bank entry that has been asked the fewest times.
pub(crate) fn topic_jaccard(a: &str, b: &str) -> f64 {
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

pub(crate) fn is_candidate_pair(a: &str, b: &str) -> bool {
    if topic_jaccard(a, b) >= 0.5 {
        return true;
    }
    // Substring: one name fully contained in the other
    let an = a.to_lowercase();
    let bn = b.to_lowercase();
    an.contains(bn.as_str()) || bn.contains(an.as_str())
}

/// Merge two question banks, deduplicating by question text, capped at 8 items.
pub(crate) fn merge_question_banks(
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

pub(crate) fn run_dedupe(db: &Db, teacher: &Teacher, dry_run: bool, auto: bool) -> Result<()> {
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
pub(crate) const EXPLORE_DOC_FILES: &[&str] = &[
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

pub(crate) const EXPLORE_DOC_DIRS: &[&str] = &[
    "docs/decisions",
    "docs/architecture",
    "docs/adr",
    "docs",
    "architecture",
];

pub(crate) const MAX_EXPLORE_FILE_BYTES: u64 = 64 * 1024;
pub(crate) const MAX_EXPLORE_DOCS: usize = 12;

pub(crate) fn show_project_context(db: &Db) -> Result<()> {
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

pub(crate) fn run_explore(db: &Db, teacher: &Teacher, force: bool, quiet: bool) -> Result<()> {
    let project_path = project_path_str()?;
    let project_name = std::path::Path::new(&project_path)
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".into());

    if !quiet {
        print_header();
        println!("  Exploring {}...\n", project_path.dimmed());
    }

    if !force
        && let Ok(Some(existing)) = db.get_project_context(&project_path) {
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
pub(crate) fn collect_project_docs(project_root: &std::path::Path) -> Result<Vec<(String, String)>> {
    let mut found: Vec<(String, String)> = Vec::new();
    let mut seen: std::collections::HashSet<std::path::PathBuf> = std::collections::HashSet::new();

    // Top-level marker files
    for name in EXPLORE_DOC_FILES {
        let path = project_root.join(name);
        if let Ok(canonical) = path.canonicalize()
            && seen.insert(canonical.clone())
                && let Some(content) = read_capped(&path) {
                    found.push((name.to_string(), content));
                    if found.len() >= MAX_EXPLORE_DOCS {
                        return Ok(found);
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
            if let Ok(canonical) = path.canonicalize()
                && !seen.insert(canonical) {
                    continue;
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

pub(crate) fn read_capped(path: &std::path::Path) -> Option<String> {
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

