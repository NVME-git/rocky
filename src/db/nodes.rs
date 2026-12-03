use anyhow::Result;
use chrono::{Local, NaiveDate};
use rusqlite::params;

use crate::fsrs;
use crate::node::{Kind, Node, QuestionBankItem};
use crate::obsidian;

use super::Db;

impl Db {
    pub fn all_nodes(&self) -> Result<Vec<Node>> {
        let conn = self.connect()?;
        // Soft-deleted topics live in the recycle bin and must not appear
        // in any "live" view. discarded_nodes() is the explicit opt-in.
        let mut stmt = conn.prepare("SELECT * FROM nodes WHERE discarded_at IS NULL ORDER BY topic")?;
        let nodes = stmt
            .query_map([], |row| Self::row_to_node(&conn, row))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(nodes)
    }

    pub fn discarded_nodes(&self) -> Result<Vec<Node>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT * FROM nodes WHERE discarded_at IS NOT NULL ORDER BY discarded_at DESC"
        )?;
        let nodes = stmt
            .query_map([], |row| Self::row_to_node(&conn, row))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(nodes)
    }

    pub fn discard_node(&self, node_id: &str) -> Result<bool> {
        let conn = self.connect()?;
        let n = conn.execute(
            "UPDATE nodes SET discarded_at = ? WHERE id = ? AND discarded_at IS NULL",
            params![Self::now(), node_id],
        )?;
        Ok(n > 0)
    }

    pub fn restore_node(&self, node_id: &str) -> Result<bool> {
        let conn = self.connect()?;
        let n = conn.execute(
            "UPDATE nodes SET discarded_at = NULL WHERE id = ?",
            params![node_id],
        )?;
        Ok(n > 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add_or_update(
        &self,
        topic: &str,
        score: f64,
        kind: &Kind,
        domain: &str,
        description: &str,
        context: &str,
        last_reviewed_override: Option<NaiveDate>,
        repo: &str,
        created_at_override: Option<NaiveDate>,
    ) -> Result<()> {
        let node_id = Self::node_id(topic);
        let reviewed = last_reviewed_override
            .unwrap_or_else(|| Local::now().date_naive())
            .to_string();
        let today = Self::today();
        let created_at = created_at_override
            .map(|d| d.to_string())
            .unwrap_or_else(|| today.clone());

        let conn = self.connect()?;

        let existing = {
            let mut stmt = conn.prepare("SELECT * FROM nodes WHERE id = ?")?;
            let mut rows = stmt.query(params![node_id])?;
            if let Some(row) = rows.next()? {
                Some(Self::row_to_node(&conn, row)?)
            } else {
                None
            }
        };

        if let Some(node) = existing {
            let r = fsrs::retrievability(node.stability, node.last_reviewed);
            let (new_s, new_d) = fsrs::update_after_review(node.stability, node.difficulty, r, score);
            let effective_domain = if !domain.is_empty() && node.domain.is_empty() {
                domain
            } else if !node.domain.is_empty() {
                &node.domain
            } else {
                domain
            };
            // repo only backfills if not already set
            let effective_repo = if !repo.is_empty() && node.repo.is_empty() { repo } else { &node.repo };
            // Advance last_reviewed / last_encountered only if the override is
            // newer than the current value — merging in an older commit must
            // not roll the FSRS clock backwards.
            conn.execute(
                "UPDATE nodes SET
                    stability        = ?1,
                    difficulty       = ?2,
                    last_reviewed    = CASE WHEN ?3 > last_reviewed THEN ?3 ELSE last_reviewed END,
                    last_encountered = CASE WHEN ?4 > last_encountered THEN ?4 ELSE last_encountered END,
                    review_count     = review_count + 1,
                    kind             = ?5,
                    domain           = ?6,
                    description      = CASE WHEN description = '' THEN ?7 ELSE description END,
                    repo             = ?8
                 WHERE id = ?9",
                params![new_s, new_d, reviewed, reviewed, kind.as_str(), effective_domain, description, effective_repo, node_id],
            )?;
        } else {
            let mut stability = fsrs::initial_stability(kind);
            if score < 0.4 {
                stability *= 0.3;
            } else if score < 0.65 {
                stability *= 0.6;
            }
            // Seed repos[] with the canonical repo at insert time so the
            // invariant `repos[] ⊇ {repo}` holds from the first write, even
            // if no subsequent record_topic_encounter fires (manual add,
            // legacy callers, etc.).
            let initial_repos = if repo.is_empty() {
                "[]".to_string()
            } else {
                serde_json::to_string(&[repo])?
            };
            conn.execute(
                "INSERT INTO nodes
                    (id, topic, kind, domain, description, difficulty, stability,
                     last_reviewed, last_encountered, review_count, created_at, repo, repos)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0.3, ?6, ?7, ?8, 1, ?9, ?10, ?11)",
                params![node_id, topic, kind.as_str(), domain, description, stability, reviewed, reviewed, created_at, repo, initial_repos],
            )?;
        }

        if !context.is_empty() {
            conn.execute(
                "INSERT OR IGNORE INTO contexts (node_id, context, added_at) VALUES (?, ?, ?)",
                params![node_id, context, today],
            )?;
        }
        drop(conn);

        // Write Obsidian PKG file (best-effort — never block on failure)
        if let Ok(Some(node)) = self.get_node(topic) {
            let (_, mastery, _) = self.node_recall(&node);
            obsidian::write_node(&node, &self.pkg_dir, mastery).ok();
        }

        Ok(())
    }

    pub fn set_canonical_qa(&self, topic: &str, question: &str, answer: &str, clue: &str) -> Result<()> {
        let node_id = Self::node_id(topic);
        let conn = self.connect()?;
        conn.execute(
            "UPDATE nodes SET canonical_question = ?1, canonical_answer = ?2, canonical_clue = ?3 WHERE id = ?4",
            params![question, answer, clue, node_id],
        )?;
        Ok(())
    }

    pub fn mark_encountered(&self, topic: &str) -> Result<()> {
        let node_id = Self::node_id(topic);
        let conn = self.connect()?;
        conn.execute(
            "UPDATE nodes SET last_encountered = ? WHERE id = ?",
            params![Self::today(), node_id],
        )?;
        Ok(())
    }


    // ── search / delete ───────────────────────────────────────────────────────

    pub fn get_nodes_by_date(&self, since: Option<&str>, before: Option<&str>) -> Result<Vec<Node>> {
        let conn = self.connect()?;
        // Use sentinel values so we can always bind two params
        let since_val  = since.unwrap_or("0000-00-00");
        let before_val = before.unwrap_or("9999-99-99");
        let mut stmt = conn.prepare(
            "SELECT * FROM nodes WHERE kind != 'domain' AND discarded_at IS NULL
             AND created_at >= ?1 AND created_at <= ?2
             ORDER BY created_at DESC, topic",
        )?;
        let nodes: Vec<Node> = stmt
            .query_map(params![since_val, before_val], |row| Self::row_to_node(&conn, row))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(nodes)
    }

    pub fn search_nodes(&self, query: &str) -> Result<Vec<Node>> {
        let conn = self.connect()?;
        let escaped = query
            .to_lowercase()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let mut stmt = conn.prepare(
            "SELECT * FROM nodes WHERE kind != 'domain' AND discarded_at IS NULL \
             AND (LOWER(topic) LIKE ? ESCAPE '\\' OR LOWER(description) LIKE ? ESCAPE '\\') ORDER BY topic",
        )?;
        let nodes = stmt
            .query_map(params![pattern, pattern], |row| Self::row_to_node(&conn, row))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(nodes)
    }

    pub fn delete_node(&self, node_id: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute("DELETE FROM nodes WHERE id = ?", params![node_id])?;
        Ok(())
    }

    /// Update a node's topic name and description in-place (after a custom-name merge).
    pub fn update_topic_name(&self, id: &str, new_topic: &str, new_description: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE nodes SET topic = ?, description = ? WHERE id = ?",
            params![new_topic, new_description, id],
        )?;
        Ok(())
    }

    /// Merge `delete_id` into `keep_id`: copies contexts, reviews, lessons, and
    /// metadata (question_bank, source_commits, repos, counts), reroutes edges,
    /// then deletes the duplicate node — all atomically in a single transaction.
    pub fn merge_nodes(&self, keep_id: &str, delete_id: &str) -> Result<()> {
        use rusqlite::OptionalExtension;
        if keep_id == delete_id {
            return Ok(());
        }
        let mut conn = self.connect()?;
        let tx = conn.transaction()?;

        // Merge JSON arrays & counts from delete_id into keep_id
        let keep_meta: Option<(i64, i64, String, String, String)> = tx
            .query_row(
                "SELECT encounter_count, review_count, source_commits, question_bank, repos FROM nodes WHERE id = ?",
                params![keep_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        let del_meta: Option<(i64, i64, String, String, String)> = tx
            .query_row(
                "SELECT encounter_count, review_count, source_commits, question_bank, repos FROM nodes WHERE id = ?",
                params![delete_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;

        if let (Some((k_enc, k_rev, k_commits, k_bank, k_repos)), Some((d_enc, d_rev, d_commits, d_bank, d_repos))) = (keep_meta, del_meta) {
            let mut commits: Vec<String> = serde_json::from_str(&k_commits).unwrap_or_default();
            for c in serde_json::from_str::<Vec<String>>(&d_commits).unwrap_or_default() {
                if !commits.contains(&c) {
                    commits.push(c);
                }
            }
            let mut repos: Vec<String> = serde_json::from_str(&k_repos).unwrap_or_default();
            for r in serde_json::from_str::<Vec<String>>(&d_repos).unwrap_or_default() {
                if !repos.contains(&r) {
                    repos.push(r);
                }
            }
            let mut bank: Vec<QuestionBankItem> = serde_json::from_str(&k_bank).unwrap_or_default();
            for q in serde_json::from_str::<Vec<QuestionBankItem>>(&d_bank).unwrap_or_default() {
                let norm = q.question.trim().to_lowercase();
                if !bank.iter().any(|b| b.question.trim().to_lowercase() == norm) {
                    bank.push(q);
                }
            }
            tx.execute(
                "UPDATE nodes SET encounter_count = ?, review_count = ?, source_commits = ?, question_bank = ?, repos = ? WHERE id = ?",
                params![
                    k_enc + d_enc,
                    k_rev + d_rev,
                    serde_json::to_string(&commits).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&bank).unwrap_or_else(|_| "[]".into()),
                    serde_json::to_string(&repos).unwrap_or_else(|_| "[]".into()),
                    keep_id,
                ],
            )?;
        }

        // Copy contexts (deduped by PRIMARY KEY(node_id, context))
        tx.execute(
            "INSERT OR IGNORE INTO contexts (node_id, context, added_at)
             SELECT ?, context, added_at FROM contexts WHERE node_id = ?",
            params![keep_id, delete_id],
        )?;

        // Copy reviews (auto-increment id, no unique constraint)
        tx.execute(
            "INSERT INTO reviews (node_id, reviewed_at, question, answer, feedback, score)
             SELECT ?, reviewed_at, question, answer, feedback, score
             FROM reviews WHERE node_id = ?",
            params![keep_id, delete_id],
        )?;

        // Reassign captured study lessons so ON DELETE CASCADE does not destroy them
        tx.execute(
            "UPDATE lessons SET node_id = ? WHERE node_id = ?",
            params![keep_id, delete_id],
        )?;

        // Reroute edges: avoid creating self-loops on keep_id
        tx.execute(
            "UPDATE edges SET source_id = ? WHERE source_id = ? AND target_id != ?",
            params![keep_id, delete_id, keep_id],
        )?;
        tx.execute(
            "UPDATE edges SET target_id = ? WHERE target_id = ? AND source_id != ?",
            params![keep_id, delete_id, keep_id],
        )?;
        // Remove any self-loops created on keep_id
        tx.execute(
            "DELETE FROM edges WHERE source_id = ? AND target_id = ?",
            params![keep_id, keep_id],
        )?;

        // Delete node — FK CASCADE cleans up remaining contexts, reviews, edges
        tx.execute("DELETE FROM nodes WHERE id = ?", params![delete_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Set the domain on an undomained node (used by classify command).
    pub fn set_domain(&self, node_id: &str, domain: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute("UPDATE nodes SET domain = ? WHERE id = ?", params![domain, node_id])?;
        Ok(())
    }

    /// Returns nodes that have no domain assigned yet.
    /// Nodes that have a canonical question but no clue yet — targets for retroactive clue generation.
    pub fn nodes_missing_clue(&self) -> Result<Vec<Node>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT * FROM nodes WHERE discarded_at IS NULL \
             AND canonical_question != '' AND canonical_clue = '' ORDER BY topic"
        )?;
        let nodes = stmt
            .query_map([], |row| Self::row_to_node(&conn, row))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(nodes)
    }

    /// Nodes with no question bank yet (legacy nodes from before the bank existed,
    /// or nodes whose extraction succeeded but whose bank generation failed).
    pub fn nodes_missing_question_bank(&self) -> Result<Vec<Node>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT * FROM nodes \
             WHERE discarded_at IS NULL \
               AND (question_bank = '' OR question_bank = '[]') \
               AND domain != 'taxonomy' \
             ORDER BY topic"
        )?;
        let nodes = stmt
            .query_map([], |row| Self::row_to_node(&conn, row))?
            .filter_map(|r| r.ok())
            .filter(|n| !matches!(n.kind, crate::node::Kind::Domain))
            .collect();
        Ok(nodes)
    }

    pub fn undomained_nodes(&self) -> Result<Vec<Node>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT * FROM nodes WHERE discarded_at IS NULL AND domain = '' ORDER BY topic")?;
        let nodes = stmt
            .query_map([], |row| Self::row_to_node(&conn, row))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(nodes)
    }


    // ── node enrichment ──────────────────────────────────────────────────────

    /// Save a question bank for a node (overwrites existing bank).
    pub fn set_question_bank(&self, topic: &str, bank: &[QuestionBankItem]) -> Result<()> {
        let node_id = Self::node_id(topic);
        let conn = self.connect()?;
        let json = serde_json::to_string(bank)?;
        conn.execute(
            "UPDATE nodes SET question_bank = ? WHERE id = ?",
            params![json, node_id],
        )?;
        Ok(())
    }

    /// Increment encounter_count, append a commit SHA to source_commits, and
    /// add the originating repo to `repos` if not already present.
    /// Used when an existing topic is matched again (Layer 1 dedup).
    pub fn record_topic_encounter(&self, topic: &str, commit_sha: &str, repo: &str) -> Result<()> {
        let node_id = Self::node_id(topic);
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT source_commits, repos FROM nodes WHERE id = ?")?;
        let mut rows = stmt.query(params![node_id])?;
        if let Some(row) = rows.next()? {
            let commits_json: String = row.get(0)?;
            let mut commits: Vec<String> = serde_json::from_str(&commits_json).unwrap_or_default();
            if !commit_sha.is_empty() && !commits.contains(&commit_sha.to_string()) {
                commits.push(commit_sha.to_string());
            }
            let repos_json: String = row.get::<_, String>(1).unwrap_or_else(|_| "[]".into());
            let mut repos: Vec<String> = serde_json::from_str(&repos_json).unwrap_or_default();
            if !repo.is_empty() && !repos.contains(&repo.to_string()) {
                repos.push(repo.to_string());
            }
            let new_commits = serde_json::to_string(&commits)?;
            let new_repos = serde_json::to_string(&repos)?;
            conn.execute(
                "UPDATE nodes SET source_commits = ?, repos = ?, encounter_count = encounter_count + 1 WHERE id = ?",
                params![new_commits, new_repos, node_id],
            )?;
        }
        Ok(())
    }

    /// Append a single question to a topic's question_bank (no duplicates by
    /// question text). Used by `rocky add-question` so the rocky-quiz skill can
    /// persist generated questions for future rotation.
    pub fn append_question(&self, topic: &str, item: QuestionBankItem) -> Result<bool> {
        let node_id = Self::node_id(topic);
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT question_bank FROM nodes WHERE id = ?")?;
        let mut rows = stmt.query(params![node_id])?;
        if let Some(row) = rows.next()? {
            let bank_json: String = row.get(0)?;
            let mut bank: Vec<QuestionBankItem> = serde_json::from_str(&bank_json).unwrap_or_default();
            if bank.iter().any(|q| q.question.trim() == item.question.trim()) {
                return Ok(false); // already present
            }
            bank.push(item);
            let new_json = serde_json::to_string(&bank)?;
            conn.execute("UPDATE nodes SET question_bank = ? WHERE id = ?", params![new_json, node_id])?;
            Ok(true)
        } else {
            anyhow::bail!("topic not found: {topic}")
        }
    }

    /// Replace a node's description in place. Used by the lesson-enrichment
    /// flow when the LLM proposes a refined description from a captured
    /// teaching conversation.
    #[allow(dead_code)]
    pub fn set_description(&self, node_id: &str, description: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE nodes SET description = ? WHERE id = ?",
            params![description, node_id],
        )?;
        Ok(())
    }


    /// Hard-delete a node (and cascading contexts/edges/reviews via FK).
    /// Returns true if a row was removed.
    pub fn delete_node_by_topic(&self, topic: &str) -> Result<bool> {
        let node_id = Self::node_id(topic);
        let conn = self.connect()?;
        let n = conn.execute("DELETE FROM nodes WHERE id = ?", params![node_id])?;
        Ok(n > 0)
    }

}
