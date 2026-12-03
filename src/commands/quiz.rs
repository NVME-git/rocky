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

pub(crate) const MAX_QUESTIONS: u32 = 3;

pub(crate) fn run_task(db: &Db, teacher: &Teacher, session: &Session, p: &personality::Personality, task: &str, mode: &str, edge_reuse: &config::EdgeReuse) -> Result<()> {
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
pub(crate) fn run_socratic_loop(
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
        if let Ok(Some(node)) = db.get_node(topic)
            && let Ok(edges) = db.get_edges_for_node(&node.id) {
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
        // Prefer the question_bank (rotates through least-asked), fall back to
        // canonical_question, then generate live.
        if let Ok(Some(ref n)) = db.get_node(topic) {
            if !n.question_bank.is_empty()
                && let Some((idx, q)) = pick_least_asked(&n.question_bank) {
                    let mut bank = n.question_bank.clone();
                    bank[idx].asked_count = bank[idx].asked_count.saturating_add(1);
                    db.set_question_bank(topic, &bank).ok();
                    // Sync canonical_qa to the chosen question so answer/clue lookups below
                    // pick up the correct triple without further changes.
                    db.set_canonical_qa(topic, &q.question, &q.answer, &q.clue).ok();
                    break 'q q.question.clone();
                }
            if !n.canonical_question.is_empty() {
                break 'q n.canonical_question.clone();
            }
        }
        // Prefer the diff-grounded pre-generated question over a fresh LLM call —
        // it's already richer in context and we'll persist it as canonical below.
        if let Some((q, _, _)) = pregenerated_qa
            && !q.is_empty() {
                break 'q q.clone();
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

        if let Some(followup) = result.followup
            && questions_asked < MAX_QUESTIONS {
                if let Some(msg) = p.partial() { println!("   {msg}"); }
                println!();
                question = followup;
                continue;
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

pub(crate) fn run_quiz_topic(db: &Db, teacher: &Teacher, session: &Session, p: &personality::Personality, query: &str, edge_reuse: &config::EdgeReuse, cli_voice: Option<&voice::CliVoice>) -> Result<()> {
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
            if let Ok(n) = part.parse::<usize>()
                && n >= 1 && n <= matches.len() {
                    sel.push(&matches[n - 1]);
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

pub(crate) fn run_quiz(db: &Db, teacher: &Teacher, session: &Session, p: &personality::Personality, hours: u32, edge_reuse: &config::EdgeReuse, cli_voice: Option<&voice::CliVoice>) -> Result<()> {
    print_header();
    p.print_rocky(false);

    let repo = detect_repo_name();

    // Streak
    if let Ok(streak) = session.update_streak()
        && let Some(msg) = p.streak(streak) {
            println!("  {msg}\n");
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


pub(crate) fn print_milestone(db: &Db, p: &personality::Personality, _topic: &str) {
    if let Ok((_, known, _, _)) = db.summary()
        && let Some(msg) = p.milestone(known) {
            p.print_rocky(true);
            println!("   {msg}");
        }
}

/// Save a topic to the local project queue (.rocky) without writing to the global PKG.
pub(crate) fn pick_least_asked(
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
pub(crate) fn read_answer_cli(cli_voice: Option<&voice::CliVoice>) -> Result<String> {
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
