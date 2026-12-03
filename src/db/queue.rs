use anyhow::Result;
use rusqlite::params;

use super::Db;

use super::{PendingDiff, ProjectContext};

impl Db {
    // ── session state ─────────────────────────────────────────────────────────

    pub fn session_get(&self, key: &str) -> Result<Option<String>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT value FROM session_state WHERE key = ?")?;
        let mut rows = stmt.query(params![key])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    pub fn session_set(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO session_state (key, value, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            params![key, value, Self::now()],
        )?;
        Ok(())
    }

    pub fn total_quizzes(&self) -> Result<i64> {
        let v = self.session_get("total_quizzes")?;
        Ok(v.unwrap_or_default().parse().unwrap_or(0))
    }

    pub fn increment_total_quizzes(&self) -> Result<()> {
        let count = self.total_quizzes()?;
        self.session_set("total_quizzes", &(count + 1).to_string())
    }

    // ── project context ──────────────────────────────────────────────────────

    /// Read the project context summary for a given project path.
    pub fn get_project_context(&self, project_path: &str) -> Result<Option<ProjectContext>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT summary, sources, last_explored_at, commits_since_explore
             FROM project_context WHERE project_path = ?",
        )?;
        let mut rows = stmt.query(params![project_path])?;
        if let Some(row) = rows.next()? {
            let sources_json: String = row.get(1)?;
            let sources: Vec<String> = serde_json::from_str(&sources_json).unwrap_or_default();
            Ok(Some(ProjectContext {
                summary: row.get(0)?,
                sources,
                last_explored_at: row.get(2)?,
                commits_since_explore: row.get(3)?,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn upsert_project_context(
        &self,
        project_path: &str,
        summary: &str,
        sources: &[String],
    ) -> Result<()> {
        let conn = self.connect()?;
        let sources_json = serde_json::to_string(sources)?;
        conn.execute(
            "INSERT INTO project_context (project_path, summary, sources, last_explored_at, commits_since_explore)
             VALUES (?1, ?2, ?3, ?4, 0)
             ON CONFLICT(project_path) DO UPDATE SET
                summary = excluded.summary,
                sources = excluded.sources,
                last_explored_at = excluded.last_explored_at,
                commits_since_explore = 0",
            params![project_path, summary, sources_json, Self::now()],
        )?;
        Ok(())
    }

    /// Bump the commit counter; called from the post-commit hook.
    pub fn bump_commits_since_explore(&self, project_path: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE project_context SET commits_since_explore = commits_since_explore + 1
             WHERE project_path = ?",
            params![project_path],
        )?;
        Ok(())
    }

    // ── pending diffs queue ──────────────────────────────────────────────────

    pub fn queue_pending_diff(
        &self,
        project_path: &str,
        commit_sha: &str,
        commit_msg: &str,
        diff: &str,
    ) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO pending_diffs (project_path, commit_sha, commit_msg, diff, queued_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![project_path, commit_sha, commit_msg, diff, Self::now()],
        )?;
        Ok(())
    }

    /// Read pending diffs without removing them. Used by `rocky checkpoint diff`
    /// so the agent can inspect the queue, extract topics, and only call
    /// `rocky checkpoint mark` once it has succeeded.
    pub fn peek_pending_diffs(&self, project_path: &str) -> Result<Vec<PendingDiff>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, commit_sha, commit_msg, diff, queued_at
             FROM pending_diffs WHERE project_path = ? ORDER BY id ASC",
        )?;
        let diffs: Vec<PendingDiff> = stmt
            .query_map(params![project_path], |r| {
                Ok(PendingDiff {
                    id: r.get(0)?,
                    commit_sha: r.get(1)?,
                    commit_msg: r.get(2)?,
                    diff: r.get(3)?,
                    queued_at: r.get(4)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(diffs)
    }

    #[allow(dead_code)]
    pub fn drain_pending_diffs(&self, project_path: &str) -> Result<Vec<PendingDiff>> {
        self.drain_pending_diffs_up_to(project_path, None)
    }

    pub fn drain_pending_diffs_up_to(
        &self,
        project_path: &str,
        up_to_id: Option<i64>,
    ) -> Result<Vec<PendingDiff>> {
        let conn = self.connect()?;
        let diffs: Vec<PendingDiff> = if let Some(max_id) = up_to_id {
            let mut stmt = conn.prepare(
                "SELECT id, commit_sha, commit_msg, diff, queued_at
                 FROM pending_diffs WHERE project_path = ?1 AND id <= ?2 ORDER BY id ASC",
            )?;
            
            stmt
                .query_map(params![project_path, max_id], |r| {
                    Ok(PendingDiff {
                        id: r.get(0)?,
                        commit_sha: r.get(1)?,
                        commit_msg: r.get(2)?,
                        diff: r.get(3)?,
                        queued_at: r.get(4)?,
                    })
                })?
                .filter_map(|r| r.ok())
                .collect()
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, commit_sha, commit_msg, diff, queued_at
                 FROM pending_diffs WHERE project_path = ?1 ORDER BY id ASC",
            )?;
            
            stmt
                .query_map(params![project_path], |r| {
                    Ok(PendingDiff {
                        id: r.get(0)?,
                        commit_sha: r.get(1)?,
                        commit_msg: r.get(2)?,
                        diff: r.get(3)?,
                        queued_at: r.get(4)?,
                    })
                })?
                .filter_map(|r| r.ok())
                .collect()
        };

        if let Some(max_seen_id) = up_to_id.or_else(|| diffs.iter().map(|d| d.id).max()) {
            conn.execute(
                "DELETE FROM pending_diffs WHERE project_path = ?1 AND id <= ?2",
                params![project_path, max_seen_id],
            )?;
        }
        Ok(diffs)
    }

}
