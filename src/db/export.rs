use anyhow::{Context, Result};
use chrono::Local;
use rusqlite::params;

use crate::node::Node;

use super::{
    Db, Edge, EdgeExport, EdgeKind, IqSnapshotExport, LessonExport, NodeExport, PkgExport,
    ReviewExport,
};

impl Db {
    // ── JSON backup / restore ─────────────────────────────────────────────────

    pub fn export_pkg_json(&self, path: &std::path::Path) -> Result<()> {
        let mut conn = self.connect()?;
        // Snapshot all tables consistently on a single connection/transaction.
        let tx = conn.transaction()?;

        // Include ALL nodes (active + soft-deleted) so recycle-bin items and
        // their foreign-keyed reviews/lessons restore losslessly without FK errors.
        let nodes: Vec<Node> = {
            let mut stmt = tx.prepare("SELECT * FROM nodes ORDER BY topic ASC")?;
            let rows = stmt.query_map([], |r| Self::row_to_node(&tx, r))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        let edges: Vec<Edge> = {
            let mut stmt = tx.prepare("SELECT * FROM edges ORDER BY created_at DESC")?;
            let rows = stmt.query_map([], |r| {
                let kind_str: String = r.get("kind")?;
                Ok(Edge {
                    id: r.get("id")?,
                    source_id: r.get("source_id")?,
                    target_id: r.get("target_id")?,
                    kind: EdgeKind::from_str(&kind_str),
                    description: r.get("description")?,
                    strength: r.get("strength")?,
                    created_at: r.get("created_at")?,
                    last_fired: r.get("last_fired")?,
                    last_fired_session: r.get("last_fired_session").unwrap_or(None),
                })
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        let mut state_map = std::collections::HashMap::new();
        {
            let mut stmt = tx.prepare("SELECT key, value FROM session_state")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for row in rows {
                let (k, v) = row?;
                state_map.insert(k, v);
            }
        }

        let reviews_out: Vec<ReviewExport> = {
            let mut rev_stmt = tx.prepare(
                "SELECT node_id, reviewed_at, question, answer, feedback, score FROM reviews ORDER BY id ASC",
            )?;
            let rev_rows = rev_stmt.query_map([], |r| {
                Ok(ReviewExport {
                    node_id: r.get(0)?,
                    reviewed_at: r.get(1)?,
                    question: r.get(2)?,
                    answer: r.get(3)?,
                    feedback: r.get(4)?,
                    score: r.get(5)?,
                })
            })?;
            rev_rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        let lessons_out: Vec<LessonExport> = {
            let mut stmt = tx.prepare(
                "SELECT id, node_id, source_url, source_agent, raw_content, enriched_at,
                        enrichment_summary, added_questions, enrichment_error, created_at
                 FROM lessons ORDER BY created_at ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(LessonExport {
                    id: r.get(0)?,
                    node_id: r.get(1)?,
                    source_url: r.get(2)?,
                    source_agent: r.get(3)?,
                    raw_content: r.get(4)?,
                    enriched_at: r.get(5)?,
                    enrichment_summary: r.get(6)?,
                    added_questions: r.get(7)?,
                    enrichment_error: r.get(8)?,
                    created_at: r.get(9)?,
                })
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        let iq_snapshots_out: Vec<IqSnapshotExport> = {
            let mut stmt = tx.prepare(
                "SELECT date, rocky_iq, prompt_iq FROM iq_snapshots ORDER BY date ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(IqSnapshotExport {
                    date: r.get(0)?,
                    rocky_iq: r.get(1)?,
                    prompt_iq: r.get(2)?,
                })
            })?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };

        drop(tx);

        let export = PkgExport {
            version: 2,
            exported_at: Local::now().to_rfc3339(),
            session_state: state_map,
            nodes: nodes.iter().map(NodeExport::from_node).collect(),
            edges: edges.iter().map(EdgeExport::from_edge).collect(),
            reviews: reviews_out,
            lessons: lessons_out,
            iq_snapshots: iq_snapshots_out,
        };

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let payload = serde_json::to_string_pretty(&export)?;
        // Atomic write via sibling temp file + rename so crashes never truncate pkg.json
        let tmp_path = path.with_extension("json.tmp");
        std::fs::write(&tmp_path, payload)?;
        std::fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn import_pkg_json(&self, path: &std::path::Path) -> Result<usize> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading {}", path.display()))?;
        let export: PkgExport = serde_json::from_str(&text)?;
        let mut conn = self.connect()?;
        let tx = conn.transaction()?;

        tx.execute_batch(
            "DELETE FROM lessons; DELETE FROM reviews; DELETE FROM edges; DELETE FROM contexts; DELETE FROM nodes; DELETE FROM session_state; DELETE FROM iq_snapshots;",
        )?;

        let mut node_ids = std::collections::HashSet::with_capacity(export.nodes.len());
        for n in &export.nodes {
            node_ids.insert(n.id.as_str());
            let source_commits_json = serde_json::to_string(&n.source_commits).unwrap_or_else(|_| "[]".into());
            let question_bank_json = serde_json::to_string(&n.question_bank).unwrap_or_else(|_| "[]".into());
            let repos_json = if n.repos.is_empty() && !n.repo.is_empty() {
                serde_json::to_string(&[&n.repo]).unwrap_or_else(|_| "[]".into())
            } else {
                serde_json::to_string(&n.repos).unwrap_or_else(|_| "[]".into())
            };
            let encounter_count = if n.encounter_count <= 0 { 1 } else { n.encounter_count };

            tx.execute(
                "INSERT INTO nodes (
                     id, topic, kind, domain, description, difficulty, stability,
                     last_reviewed, last_encountered, review_count, created_at,
                     canonical_question, canonical_answer, canonical_clue,
                     repo, encounter_count, source_commits, question_bank, repos, discarded_at
                 )
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
                params![
                    n.id, n.topic, n.kind, n.domain, n.description,
                    n.difficulty, n.stability, n.last_reviewed, n.last_encountered,
                    n.review_count, n.created_at,
                    n.canonical_question, n.canonical_answer, n.canonical_clue,
                    n.repo, encounter_count, source_commits_json, question_bank_json,
                    repos_json, n.discarded_at
                ],
            )?;
            for ctx in &n.contexts {
                tx.execute(
                    "INSERT OR IGNORE INTO contexts (node_id, context, added_at) VALUES (?,?,?)",
                    params![n.id, ctx, n.last_reviewed],
                )?;
            }
        }

        for e in &export.edges {
            if !node_ids.contains(e.source_id.as_str()) || !node_ids.contains(e.target_id.as_str()) {
                continue;
            }
            tx.execute(
                "INSERT OR IGNORE INTO edges
                 (id, source_id, target_id, kind, description, strength, created_at, last_fired, last_fired_session)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    e.id, e.source_id, e.target_id, e.kind, e.description,
                    e.strength, e.created_at, e.last_fired, e.last_fired_session
                ],
            )?;
        }

        for r in &export.reviews {
            // Guard against older exports that omitted soft-deleted nodes while including their reviews
            if !node_ids.contains(r.node_id.as_str()) {
                continue;
            }
            tx.execute(
                "INSERT INTO reviews (node_id, reviewed_at, question, answer, feedback, score)
                 VALUES (?1,?2,?3,?4,?5,?6)",
                params![r.node_id, r.reviewed_at, r.question, r.answer, r.feedback, r.score],
            )?;
        }

        for l in &export.lessons {
            if !node_ids.contains(l.node_id.as_str()) {
                continue;
            }
            tx.execute(
                "INSERT OR REPLACE INTO lessons (
                     id, node_id, source_url, source_agent, raw_content, enriched_at,
                     enrichment_summary, added_questions, enrichment_error, created_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    l.id, l.node_id, l.source_url, l.source_agent, l.raw_content,
                    l.enriched_at, l.enrichment_summary, l.added_questions,
                    l.enrichment_error, l.created_at
                ],
            )?;
        }

        for snap in &export.iq_snapshots {
            tx.execute(
                "INSERT OR REPLACE INTO iq_snapshots (date, rocky_iq, prompt_iq) VALUES (?1,?2,?3)",
                params![snap.date, snap.rocky_iq, snap.prompt_iq],
            )?;
        }

        for (key, value) in &export.session_state {
            tx.execute(
                "INSERT INTO session_state (key, value, updated_at) VALUES (?1,?2,?3)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
                params![key, value, Local::now().naive_local().to_string()],
            )?;
        }

        tx.commit()?;
        Ok(export.nodes.len())
    }

}
