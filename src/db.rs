/// SQLite-backed PKG storage.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{Local, NaiveDate};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::fsrs;
use crate::node::{Kind, Node, QuestionBankItem};
use crate::obsidian;

// ── Edge types ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum EdgeKind {
    Implies,
    DependsOn,
    ConflictsWith,
    PartOf,
}

impl EdgeKind {
    pub fn from_str(s: &str) -> Self {
        match s {
            "implies"        => Self::Implies,
            "depends_on"     => Self::DependsOn,
            "conflicts_with" => Self::ConflictsWith,
            "part_of"        => Self::PartOf,
            _                => Self::Implies,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Implies        => "implies",
            Self::DependsOn      => "depends_on",
            Self::ConflictsWith  => "conflicts_with",
            Self::PartOf         => "part_of",
        }
    }
}

impl std::fmt::Display for EdgeKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct Edge {
    pub id: String,
    pub source_id: String,
    pub target_id: String,
    pub kind: EdgeKind,
    pub description: String,
    pub strength: f64,
    pub created_at: String,
    pub last_fired: Option<String>,
    pub last_fired_session: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct Review {
    #[allow(dead_code)]
    pub node_id: String,
    pub reviewed_at: String,
    pub question: String,
    pub answer: String,
    pub feedback: String,
    pub score: f64,
}

/// A captured LLM conversation tied to a topic — the return trip from
/// "Teach Me Copy & Go". The user pastes the dialogue into the topic card's
/// capture surface, which POSTs it to /api/lessons; the server enriches the
/// topic (refines description + appends new question-bank items) via Teacher.
#[derive(Debug, Clone)]
pub struct Lesson {
    pub id: String,
    pub node_id: String,
    pub source_url: String,
    pub source_agent: String,
    pub raw_content: String,
    pub enriched_at: Option<String>,
    pub enrichment_summary: String,
    pub added_questions: i64,
    pub enrichment_error: Option<String>,
    pub created_at: String,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS session_state (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS nodes (
    id                   TEXT PRIMARY KEY,
    topic                TEXT NOT NULL,
    kind                 TEXT NOT NULL DEFAULT 'concept',
    domain               TEXT NOT NULL DEFAULT '',
    description          TEXT NOT NULL DEFAULT '',
    difficulty           REAL NOT NULL DEFAULT 0.3,
    stability            REAL NOT NULL DEFAULT 2.0,
    last_reviewed        TEXT NOT NULL,
    last_encountered     TEXT NOT NULL,
    review_count         INTEGER NOT NULL DEFAULT 0,
    created_at           TEXT NOT NULL,
    canonical_question   TEXT NOT NULL DEFAULT '',
    canonical_answer     TEXT NOT NULL DEFAULT '',
    canonical_clue       TEXT NOT NULL DEFAULT '',
    repo                 TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS contexts (
    node_id  TEXT NOT NULL,
    context  TEXT NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (node_id, context),
    FOREIGN KEY (node_id) REFERENCES nodes(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS edges (
    id          TEXT PRIMARY KEY,
    source_id   TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    target_id   TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL,
    description TEXT NOT NULL,
    strength    REAL NOT NULL DEFAULT 0.5,
    created_at  TEXT NOT NULL,
    last_fired  TEXT
);

CREATE INDEX IF NOT EXISTS edges_source ON edges(source_id);
CREATE INDEX IF NOT EXISTS edges_target ON edges(target_id);

CREATE TABLE IF NOT EXISTS reviews (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    node_id     TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    reviewed_at TEXT NOT NULL,
    question    TEXT NOT NULL DEFAULT '',
    answer      TEXT NOT NULL DEFAULT '',
    feedback    TEXT NOT NULL DEFAULT '',
    score       REAL NOT NULL DEFAULT 0.0
);
CREATE INDEX IF NOT EXISTS reviews_node ON reviews(node_id);

CREATE TABLE IF NOT EXISTS project_context (
    project_path           TEXT PRIMARY KEY,
    summary                TEXT NOT NULL DEFAULT '',
    sources                TEXT NOT NULL DEFAULT '[]',
    last_explored_at       TEXT NOT NULL,
    commits_since_explore  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS pending_diffs (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    project_path TEXT NOT NULL,
    commit_sha   TEXT NOT NULL,
    commit_msg   TEXT NOT NULL,
    diff         TEXT NOT NULL,
    queued_at    TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS pending_diffs_project ON pending_diffs(project_path);

CREATE TABLE IF NOT EXISTS iq_snapshots (
    date      TEXT PRIMARY KEY,
    rocky_iq  INTEGER NOT NULL,
    prompt_iq INTEGER
);

CREATE TABLE IF NOT EXISTS lessons (
    id                 TEXT PRIMARY KEY,
    node_id            TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    source_url         TEXT NOT NULL DEFAULT '',
    source_agent       TEXT NOT NULL DEFAULT '',
    raw_content        TEXT NOT NULL DEFAULT '',
    enriched_at        TEXT,
    enrichment_summary TEXT NOT NULL DEFAULT '',
    added_questions    INTEGER NOT NULL DEFAULT 0,
    enrichment_error   TEXT,
    created_at         TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS lessons_node ON lessons(node_id);
";

#[derive(Clone)]
pub struct Db {
    path: PathBuf,
    pub pkg_dir: PathBuf,
}

impl Db {
    pub fn open(path: &Path, pkg_dir: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        let db = Self { path: path.to_path_buf(), pkg_dir: pkg_dir.to_path_buf() };
        db.init()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&db.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(db)
    }

    fn connect(&self) -> Result<Connection> {
        let conn = Connection::open(&self.path)
            .with_context(|| format!("opening {:?}", self.path))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")?;
        Ok(conn)
    }

    fn init(&self) -> Result<()> {
        let conn = self.connect()?;
        // Enable WAL once on open (persistent across connections).
        conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        conn.execute_batch(SCHEMA)?;

        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 1 {
            // Idempotent v1 migrations for databases created before user_version tracking
            for sql in [
                "ALTER TABLE nodes ADD COLUMN domain TEXT NOT NULL DEFAULT ''",
                "ALTER TABLE nodes ADD COLUMN canonical_question TEXT NOT NULL DEFAULT ''",
                "ALTER TABLE nodes ADD COLUMN canonical_answer TEXT NOT NULL DEFAULT ''",
                "ALTER TABLE nodes ADD COLUMN canonical_clue TEXT NOT NULL DEFAULT ''",
                "ALTER TABLE nodes ADD COLUMN repo TEXT NOT NULL DEFAULT ''",
                "ALTER TABLE edges ADD COLUMN last_fired_session INTEGER",
                "ALTER TABLE nodes ADD COLUMN encounter_count INTEGER NOT NULL DEFAULT 1",
                "ALTER TABLE nodes ADD COLUMN source_commits TEXT NOT NULL DEFAULT '[]'",
                "ALTER TABLE nodes ADD COLUMN question_bank TEXT NOT NULL DEFAULT '[]'",
                "ALTER TABLE nodes ADD COLUMN repos TEXT NOT NULL DEFAULT '[]'",
                "ALTER TABLE nodes ADD COLUMN discarded_at TEXT",
            ] {
                let _ = conn.execute(sql, []);
            }
            conn.execute(
                "CREATE INDEX IF NOT EXISTS nodes_discarded ON nodes(discarded_at)",
                [],
            )?;
            // Backfill invariant: repos[] ⊇ {repo}
            conn.execute(
                "UPDATE nodes SET repos = json_array(repo) WHERE repo != '' AND json_array_length(repos) = 0",
                [],
            )?;
            conn.execute_batch("PRAGMA user_version = 1;")?;
        }
        Ok(())
    }

    fn node_id(topic: &str) -> String {
        topic.to_lowercase().trim().replace(' ', "-")
    }

    pub fn node_id_static(topic: &str) -> String {
        topic.to_lowercase().trim().replace(' ', "-")
    }

    fn today() -> String {
        Local::now().date_naive().to_string()
    }

    fn now() -> String {
        Local::now().naive_local().to_string()
    }

    fn parse_date(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap_or_else(|_| Local::now().date_naive())
    }

    fn row_to_node(conn: &Connection, row: &rusqlite::Row) -> rusqlite::Result<Node> {
        let id: String = row.get("id")?;
        let mut stmt = conn.prepare(
            "SELECT context FROM contexts WHERE node_id = ? ORDER BY added_at",
        )?;
        let contexts: Vec<String> = stmt
            .query_map(params![id], |r| r.get(0))?
            .filter_map(|r| r.ok())
            .collect();

        let source_commits_json: String = row.get::<_, String>("source_commits").unwrap_or_else(|_| "[]".into());
        let source_commits: Vec<String> = serde_json::from_str(&source_commits_json).unwrap_or_default();

        let question_bank_json: String = row.get::<_, String>("question_bank").unwrap_or_else(|_| "[]".into());
        let question_bank: Vec<QuestionBankItem> = serde_json::from_str(&question_bank_json).unwrap_or_default();

        let repos_json: String = row.get::<_, String>("repos").unwrap_or_else(|_| "[]".into());
        let repos: Vec<String> = serde_json::from_str(&repos_json).unwrap_or_default();

        Ok(Node {
            id: id.clone(),
            topic: row.get("topic")?,
            kind: Kind::from_str(&row.get::<_, String>("kind")?),
            domain: row.get::<_, String>("domain").unwrap_or_default(),
            description: row.get("description")?,
            difficulty: row.get("difficulty")?,
            stability: row.get("stability")?,
            last_reviewed: Self::parse_date(&row.get::<_, String>("last_reviewed")?),
            last_encountered: Self::parse_date(&row.get::<_, String>("last_encountered")?),
            review_count: row.get("review_count")?,
            contexts,
            created_at: Self::parse_date(&row.get::<_, String>("created_at")?),
            canonical_question: row.get::<_, String>("canonical_question").unwrap_or_default(),
            canonical_answer: row.get::<_, String>("canonical_answer").unwrap_or_default(),
            canonical_clue: row.get::<_, String>("canonical_clue").unwrap_or_default(),
            repo: row.get::<_, String>("repo").unwrap_or_default(),
            encounter_count: row.get::<_, i64>("encounter_count").unwrap_or(1),
            source_commits,
            question_bank,
            repos,
            discarded_at: row.get::<_, Option<String>>("discarded_at").ok().flatten(),
        })
    }

    // ── nodes ─────────────────────────────────────────────────────────────────

    pub fn get_node(&self, topic: &str) -> Result<Option<Node>> {
        let conn = self.connect()?;
        let node_id = Self::node_id(topic);
        let mut stmt = conn.prepare("SELECT * FROM nodes WHERE id = ?")?;
        let mut rows = stmt.query(params![node_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(Self::row_to_node(&conn, row)?))
        } else {
            Ok(None)
        }
    }

    pub fn get_node_by_id(&self, node_id: &str) -> Result<Option<Node>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare("SELECT * FROM nodes WHERE id = ?")?;
        let mut rows = stmt.query(params![node_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(Self::row_to_node(&conn, row)?))
        } else {
            Ok(None)
        }
    }

    pub fn record_quiz_review(&self, node_id: &str, score: f64, question: &str) -> Result<f64> {
        self.record_quiz_review_full(node_id, score, question, "", "")
    }

    /// Same as `record_quiz_review` but lets callers attach the user's answer
    /// and a feedback string to the review row (used by `rocky review` so the
    /// rocky-quiz skill can record audit info in a single round-trip).
    pub fn record_quiz_review_full(
        &self,
        node_id: &str,
        score: f64,
        question: &str,
        answer: &str,
        feedback: &str,
    ) -> Result<f64> {
        let node = self.get_node_by_id(node_id)?
            .with_context(|| format!("node not found: {node_id}"))?;
        let r = fsrs::retrievability(node.stability, node.last_reviewed);
        let (new_s, new_d) = fsrs::update_after_review(node.stability, node.difficulty, r, score);
        let today = Self::today();
        let conn = self.connect()?;
        conn.execute(
            "UPDATE nodes SET stability = ?1, difficulty = ?2, last_reviewed = ?3,
             review_count = review_count + 1 WHERE id = ?4",
            params![new_s, new_d, today, node_id],
        )?;
        self.add_review(node_id, question, answer, feedback, score)?;
        let new_r = fsrs::retrievability(new_s, Local::now().date_naive());
        Ok(new_r)
    }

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

    // ── edges ─────────────────────────────────────────────────────────────────

    #[allow(dead_code)]
    pub fn insert_edge(&self, edge: &Edge) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT OR IGNORE INTO edges
             (id, source_id, target_id, kind, description, strength, created_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                edge.id, edge.source_id, edge.target_id, edge.kind.as_str(),
                edge.description, edge.strength,
                Local::now().naive_local().to_string()
            ],
        )?;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn get_edges_for_node(&self, node_id: &str) -> Result<Vec<Edge>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, source_id, target_id, kind, description, strength, created_at, last_fired, last_fired_session
             FROM edges WHERE source_id = ?1 OR target_id = ?1
             ORDER BY strength DESC",
        )?;
        let edges = stmt
            .query_map(params![node_id], |row| {
                Ok(Edge {
                    id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    kind: EdgeKind::from_str(&row.get::<_, String>(3)?),
                    description: row.get(4)?,
                    strength: row.get(5)?,
                    created_at: row.get(6)?,
                    last_fired: row.get(7)?,
                    last_fired_session: row.get(8)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(edges)
    }

    pub fn get_all_edges(&self) -> Result<Vec<Edge>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, source_id, target_id, kind, description, strength, created_at, last_fired, last_fired_session
             FROM edges ORDER BY strength DESC",
        )?;
        let edges = stmt
            .query_map([], |row| {
                Ok(Edge {
                    id: row.get(0)?,
                    source_id: row.get(1)?,
                    target_id: row.get(2)?,
                    kind: EdgeKind::from_str(&row.get::<_, String>(3)?),
                    description: row.get(4)?,
                    strength: row.get(5)?,
                    created_at: row.get(6)?,
                    last_fired: row.get(7)?,
                    last_fired_session: row.get(8)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(edges)
    }

    #[allow(dead_code)]
    pub fn fire_edge(&self, edge_id: &str) -> Result<()> {
        let session_count = self.total_quizzes()?;
        let conn = self.connect()?;
        conn.execute(
            "UPDATE edges SET last_fired = ?1, last_fired_session = ?2 WHERE id = ?3",
            params![Local::now().naive_local().to_string(), session_count, edge_id],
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

    #[allow(dead_code)]
    pub fn edge_exists(&self, source_id: &str, target_id: &str, kind: &EdgeKind) -> Result<bool> {
        let conn = self.connect()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM edges
             WHERE ((source_id = ?1 AND target_id = ?2) OR (source_id = ?2 AND target_id = ?1))
             AND kind = ?3",
            params![source_id, target_id, kind.as_str()],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// Returns (total, most_connected_topic, most_connected_count, avg_strength).
    pub fn edge_stats(&self) -> Result<(usize, String, usize, f64)> {
        let edges = self.get_all_edges()?;
        let total = edges.len();
        if total == 0 {
            return Ok((0, String::new(), 0, 0.0));
        }
        let avg_strength = edges.iter().map(|e| e.strength).sum::<f64>() / total as f64;
        // Find node with most connections
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for e in &edges {
            *counts.entry(&e.source_id).or_insert(0) += 1;
            *counts.entry(&e.target_id).or_insert(0) += 1;
        }
        let (most_connected_id, most_count) = counts
            .into_iter()
            .max_by_key(|(_, c)| *c)
            .unwrap_or(("", 0));
        let topic = if let Ok(Some(node)) = self.get_node_by_id(most_connected_id) {
            node.topic
        } else {
            most_connected_id.to_string()
        };
        Ok((total, topic, most_count, avg_strength))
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

    // ── summary ───────────────────────────────────────────────────────────────

    pub fn summary(&self) -> Result<(usize, usize, usize, usize)> {
        let nodes = self.all_nodes()?;
        // Exclude taxonomy skeleton nodes from all user-facing counts
        let nodes: Vec<_> = nodes.into_iter().filter(|n| !n.kind.is_domain()).collect();
        let total = nodes.len();
        let mut known = 0usize;
        let mut stale = 0usize;
        for n in &nodes {
            let (_, _, recall) = self.node_recall(n);
            match fsrs::classify(recall) {
                "known" => known += 1,
                "stale" => stale += 1,
                _ => {}
            }
        }
        let gaps = total - known - stale;
        Ok((total, known, stale, gaps))
    }

    /// Seed the 13 taxonomy domain nodes if they don't already exist.
    /// These act as the structural skeleton — every topic gets a free `part_of` edge to its domain.
    pub fn ensure_taxonomy_skeleton(&self) -> Result<()> {
        const DOMAINS: &[(&str, &str)] = &[
            ("Language",     "Programming languages, syntax, type systems, and language-specific patterns and idioms."),
            ("Database",     "Databases, query languages, schema design, indexing, transactions, and data persistence."),
            ("Auth",         "Authentication, authorisation, identity management, tokens, sessions, and access control."),
            ("API",          "API design, REST, GraphQL, WebSockets, RPC, and service interfaces."),
            ("Frontend",     "UI frameworks, DOM, CSS, browser APIs, rendering, and client-side patterns."),
            ("DevOps",       "CI/CD pipelines, containers, infrastructure, deployment strategies, and operations."),
            ("Architecture", "System design, scalability patterns, distributed systems, and architectural trade-offs."),
            ("Performance",  "Optimisation, profiling, caching strategies, latency, and throughput."),
            ("Security",     "Vulnerabilities, encryption, input validation, threat modelling, and secure coding practices."),
            ("Testing",      "Unit tests, integration tests, mocking, test strategy, and quality assurance."),
            ("Tooling",      "Build systems, package managers, editors, linters, and developer productivity tools."),
            ("Data",         "Algorithms, data structures, machine learning, and data processing pipelines."),
            ("Other",        "Topics that span multiple domains or don't fit a single category."),
        ];

        for (domain, description) in DOMAINS {
            let node_id = Self::node_id(domain);
            let conn = self.connect()?;
            let exists: bool = conn
                .query_row("SELECT 1 FROM nodes WHERE id = ?", params![node_id], |_| Ok(()))
                .is_ok();
            if !exists {
                let today = Self::today();
                conn.execute(
                    "INSERT INTO nodes
                        (id, topic, kind, domain, description, difficulty, stability,
                         last_reviewed, last_encountered, review_count, created_at)
                     VALUES (?1, ?2, 'domain', ?3, ?4, 0.0, 999.0, ?5, ?6, 0, ?7)",
                    params![node_id, domain, domain, description, today, today, today],
                )?;
            }
        }
        Ok(())
    }

    pub fn add_review(
        &self,
        node_id: &str,
        question: &str,
        answer: &str,
        feedback: &str,
        score: f64,
    ) -> Result<()> {
        let conn = self.connect()?;
        conn.execute(
            "INSERT INTO reviews (node_id, reviewed_at, question, answer, feedback, score)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![node_id, Self::today(), question, answer, feedback, score],
        )?;
        Ok(())
    }

    /// Number of distinct calendar days the user has at least one review on.
    /// Both LLM-evaluated answers and self-assessments land in the reviews
    /// table (record_quiz_review and add_review both write here), so this
    /// counts any active engagement with a topic regardless of how it was
    /// scored. Drives the **Rocky Days** dashboard counter.
    pub fn distinct_review_days(&self) -> Result<i64> {
        let conn = self.connect()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT date(reviewed_at)) FROM reviews",
            [],
            |row| row.get(0),
        )?;
        Ok(count)
    }

    /// Current consecutive-day review streak ending today or yesterday.
    ///
    /// Streak rules:
    ///   - If the user reviewed today, the run includes today.
    ///   - If they only reviewed yesterday (today is still open), the run is
    ///     alive but doesn't yet include today — there's still time before
    ///     midnight to extend it.
    ///   - If the most recent review was older than yesterday, the streak is 0.
    ///
    /// Drives the **Rocky Streak** dashboard counter. Distinct dates only —
    /// multiple reviews on the same day count once.
    pub fn current_review_streak(&self) -> Result<i64> {
        use chrono::Duration;
        let today = chrono::Local::now().date_naive();
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT date(reviewed_at) FROM reviews
             ORDER BY date(reviewed_at) DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            let s: String = row.get(0)?;
            NaiveDate::parse_from_str(&s, "%Y-%m-%d").map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })
        })?;
        let dates: Vec<NaiveDate> = rows.collect::<std::result::Result<Vec<_>, _>>()?;

        if dates.is_empty() {
            return Ok(0);
        }

        // Anchor: today, or yesterday with today as a grace day.
        let yesterday = today - Duration::days(1);
        let mut anchor = if dates[0] == today {
            today
        } else if dates[0] == yesterday {
            yesterday
        } else {
            return Ok(0);
        };

        let mut streak = 0i64;
        for d in &dates {
            if *d == anchor {
                streak += 1;
                anchor -= Duration::days(1);
            } else if *d < anchor {
                break;
            }
            // *d > anchor can't happen given DESC order.
        }
        Ok(streak)
    }

    /// Last `limit` review scores for a node, oldest first.
    /// Used by `fsrs::mastery` to weight the "did you actually know it" signal.
    pub fn recent_review_scores(&self, node_id: &str, limit: usize) -> Result<Vec<f64>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT score FROM (
                 SELECT score, id FROM reviews WHERE node_id = ?1 ORDER BY id DESC LIMIT ?2
             ) ORDER BY id ASC",
        )?;
        let scores: Vec<f64> = stmt
            .query_map(params![node_id, limit as i64], |r| r.get::<_, f64>(0))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(scores)
    }

    /// Combined recall metric for a node: retrievability × mastery.
    /// Use this anywhere you previously called `fsrs::classify(fsrs::retrievability(...))`.
    /// Returns (retrievability, mastery, recall_now) so callers can show all three.
    pub fn node_recall(&self, node: &Node) -> (f64, f64, f64) {
        let r = fsrs::retrievability(node.stability, node.last_reviewed);
        let scores = self.recent_review_scores(&node.id, 3).unwrap_or_default();
        let m = fsrs::mastery(&scores);
        let recall = fsrs::recall_now(r, m);
        (r, m, recall)
    }

    /// Returns true if the node is within the 48-hour grace period (created within
    /// the last 2 calendar days) AND has not yet been reviewed by the user.
    /// Grace-period nodes remain eligible for review in `due`, but do not drag down
    /// Rocky IQ until either 48 hours pass or the user completes a review.
    pub fn is_in_grace_period(&self, node: &Node) -> bool {
        if node.kind.is_domain() {
            return false;
        }
        let days = (Local::now().date_naive() - node.created_at).num_days();
        if days > 2 {
            return false;
        }
        self.recent_review_scores(&node.id, 1)
            .map(|scores| scores.is_empty())
            .unwrap_or(false)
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
            let rows = stmt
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
                .collect();
            rows
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, commit_sha, commit_msg, diff, queued_at
                 FROM pending_diffs WHERE project_path = ?1 ORDER BY id ASC",
            )?;
            let rows = stmt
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
            rows
        };

        if let Some(max_seen_id) = up_to_id.or_else(|| diffs.iter().map(|d| d.id).max()) {
            conn.execute(
                "DELETE FROM pending_diffs WHERE project_path = ?1 AND id <= ?2",
                params![project_path, max_seen_id],
            )?;
        }
        Ok(diffs)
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

    // ── lessons ─────────────────────────────────────────────────────────────

    /// Insert a freshly captured lesson (un-enriched). Returns the new lesson id.
    #[allow(dead_code)]
    pub fn insert_lesson(
        &self,
        node_id: &str,
        source_url: &str,
        source_agent: &str,
        raw_content: &str,
    ) -> Result<String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static LESSON_SEQ: AtomicU64 = AtomicU64::new(0);
        let conn = self.connect()?;
        let seq = LESSON_SEQ.fetch_add(1, Ordering::Relaxed);
        let id = format!(
            "lesson-{}-{}",
            chrono::Utc::now().timestamp_millis(),
            seq
        );
        let now = chrono::Local::now().to_rfc3339();
        conn.execute(
            "INSERT INTO lessons
              (id, node_id, source_url, source_agent, raw_content, created_at)
             VALUES (?, ?, ?, ?, ?, ?)",
            params![id, node_id, source_url, source_agent, raw_content, now],
        )?;
        Ok(id)
    }

    /// Mark a lesson processed (success). `summary` is a one-line takeaway
    /// the LLM extracted; `added` is how many new question-bank items were
    /// appended.
    #[allow(dead_code)]
    pub fn mark_lesson_enriched(
        &self,
        lesson_id: &str,
        summary: &str,
        added: i64,
    ) -> Result<()> {
        let conn = self.connect()?;
        let now = chrono::Local::now().to_rfc3339();
        conn.execute(
            "UPDATE lessons
               SET enriched_at = ?, enrichment_summary = ?, added_questions = ?,
                   enrichment_error = NULL
             WHERE id = ?",
            params![now, summary, added, lesson_id],
        )?;
        Ok(())
    }

    /// Mark a lesson processed (failure). The raw content sticks around so a
    /// future retry can re-run the enrichment.
    #[allow(dead_code)]
    pub fn mark_lesson_failed(&self, lesson_id: &str, error: &str) -> Result<()> {
        let conn = self.connect()?;
        let now = chrono::Local::now().to_rfc3339();
        conn.execute(
            "UPDATE lessons
               SET enriched_at = ?, enrichment_error = ?
             WHERE id = ?",
            params![now, error, lesson_id],
        )?;
        Ok(())
    }

    /// All lessons for a topic, newest first. Used by the web UI's lesson
    /// section on the topic detail card.
    pub fn lessons_for_node(&self, node_id: &str) -> Result<Vec<Lesson>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT id, node_id, source_url, source_agent, raw_content,
                    enriched_at, enrichment_summary, added_questions,
                    enrichment_error, created_at
               FROM lessons WHERE node_id = ?
              ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![node_id], |row| {
            Ok(Lesson {
                id:                 row.get(0)?,
                node_id:            row.get(1)?,
                source_url:         row.get(2)?,
                source_agent:       row.get(3)?,
                raw_content:        row.get(4)?,
                enriched_at:        row.get(5)?,
                enrichment_summary: row.get(6)?,
                added_questions:    row.get(7)?,
                enrichment_error:   row.get(8)?,
                created_at:         row.get(9)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows { out.push(r?); }
        Ok(out)
    }

    /// Hard-delete a node (and cascading contexts/edges/reviews via FK).
    /// Returns true if a row was removed.
    pub fn delete_node_by_topic(&self, topic: &str) -> Result<bool> {
        let node_id = Self::node_id(topic);
        let conn = self.connect()?;
        let n = conn.execute("DELETE FROM nodes WHERE id = ?", params![node_id])?;
        Ok(n > 0)
    }

    pub fn get_reviews(&self, node_id: &str) -> Result<Vec<Review>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT node_id, reviewed_at, question, answer, feedback, score
             FROM reviews WHERE node_id = ?1 ORDER BY id ASC",
        )?;
        let reviews = stmt
            .query_map(params![node_id], |row| {
                Ok(Review {
                    node_id:     row.get(0)?,
                    reviewed_at: row.get(1)?,
                    question:    row.get(2)?,
                    answer:      row.get(3)?,
                    feedback:    row.get(4)?,
                    score:       row.get(5)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        Ok(reviews)
    }

    /// Idempotently record today's IQ snapshot. The latest call within a day wins.
    pub fn record_iq_snapshot(&self, rocky_iq: i64, prompt_iq: Option<i64>) -> Result<()> {
        let conn = self.connect()?;
        let today = Self::today();
        conn.execute(
            "INSERT INTO iq_snapshots (date, rocky_iq, prompt_iq) VALUES (?1, ?2, ?3) \
             ON CONFLICT(date) DO UPDATE SET rocky_iq = excluded.rocky_iq, prompt_iq = excluded.prompt_iq",
            params![today, rocky_iq, prompt_iq],
        )?;
        Ok(())
    }

    /// Read the last `days` daily snapshots, oldest-first.
    pub fn recent_iq_snapshots(&self, days: i64) -> Result<Vec<IqSnapshot>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT date, rocky_iq, prompt_iq FROM iq_snapshots \
             ORDER BY date DESC LIMIT ?1"
        )?;
        let mut rows: Vec<IqSnapshot> = stmt
            .query_map(params![days], |row| {
                Ok(IqSnapshot {
                    date: row.get(0)?,
                    rocky_iq: row.get(1)?,
                    prompt_iq: row.get(2)?,
                })
            })?
            .filter_map(|r| r.ok())
            .collect();
        rows.reverse(); // oldest-first for charting
        Ok(rows)
    }
}

// ── value structs for new tables ─────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct IqSnapshot {
    pub date: String,
    pub rocky_iq: i64,
    pub prompt_iq: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ProjectContext {
    pub summary: String,
    pub sources: Vec<String>,
    pub last_explored_at: String,
    pub commits_since_explore: i64,
}

#[derive(Debug, Clone)]
pub struct PendingDiff {
    #[allow(dead_code)]
    pub id: i64,
    pub commit_sha: String,
    pub commit_msg: String,
    pub diff: String,
    #[allow(dead_code)]
    pub queued_at: String,
}

// ── JSON serialisation structs ────────────────────────────────────────────────

#[derive(Serialize, Deserialize)]
pub struct PkgExport {
    pub version: u32,
    pub exported_at: String,
    pub session_state: std::collections::HashMap<String, String>,
    pub nodes: Vec<NodeExport>,
    #[serde(default)]
    pub edges: Vec<EdgeExport>,
    #[serde(default)]
    pub reviews: Vec<ReviewExport>,
    #[serde(default)]
    pub lessons: Vec<LessonExport>,
    #[serde(default)]
    pub iq_snapshots: Vec<IqSnapshotExport>,
}

#[derive(Serialize, Deserialize)]
pub struct LessonExport {
    pub id: String,
    pub node_id: String,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub source_agent: String,
    #[serde(default)]
    pub raw_content: String,
    #[serde(default)]
    pub enriched_at: Option<String>,
    #[serde(default)]
    pub enrichment_summary: String,
    #[serde(default)]
    pub added_questions: i64,
    #[serde(default)]
    pub enrichment_error: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize)]
pub struct IqSnapshotExport {
    pub date: String,
    pub rocky_iq: i64,
    #[serde(default)]
    pub prompt_iq: Option<i64>,
}

#[derive(Serialize, Deserialize)]
pub struct NodeExport {
    pub id: String,
    pub topic: String,
    pub kind: String,
    pub domain: String,
    pub description: String,
    pub difficulty: f64,
    pub stability: f64,
    pub last_reviewed: String,
    pub last_encountered: String,
    pub review_count: i64,
    pub contexts: Vec<String>,
    pub created_at: String,
    #[serde(default)]
    pub canonical_question: String,
    #[serde(default)]
    pub canonical_answer: String,
    #[serde(default)]
    pub canonical_clue: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub encounter_count: i64,
    #[serde(default)]
    pub source_commits: Vec<String>,
    #[serde(default)]
    pub question_bank: Vec<QuestionBankItem>,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub discarded_at: Option<String>,
}

impl NodeExport {
    fn from_node(n: &Node) -> Self {
        Self {
            id: n.id.clone(),
            topic: n.topic.clone(),
            kind: n.kind.as_str().to_string(),
            domain: n.domain.clone(),
            description: n.description.clone(),
            difficulty: n.difficulty,
            stability: n.stability,
            last_reviewed: n.last_reviewed.to_string(),
            last_encountered: n.last_encountered.to_string(),
            review_count: n.review_count,
            contexts: n.contexts.clone(),
            created_at: n.created_at.to_string(),
            canonical_question: n.canonical_question.clone(),
            canonical_answer: n.canonical_answer.clone(),
            canonical_clue: n.canonical_clue.clone(),
            repo: n.repo.clone(),
            encounter_count: n.encounter_count,
            source_commits: n.source_commits.clone(),
            question_bank: n.question_bank.clone(),
            repos: n.repos.clone(),
            discarded_at: n.discarded_at.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct EdgeExport {
    pub id: String,
    pub source_id: String,
    pub target_id: String,
    pub kind: String,
    pub description: String,
    pub strength: f64,
    pub created_at: String,
    #[serde(default)]
    pub last_fired: Option<String>,
    #[serde(default)]
    pub last_fired_session: Option<i64>,
}

impl EdgeExport {
    fn from_edge(e: &Edge) -> Self {
        Self {
            id: e.id.clone(),
            source_id: e.source_id.clone(),
            target_id: e.target_id.clone(),
            kind: e.kind.as_str().to_string(),
            description: e.description.clone(),
            strength: e.strength,
            created_at: e.created_at.clone(),
            last_fired: e.last_fired.clone(),
            last_fired_session: e.last_fired_session,
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct ReviewExport {
    pub node_id: String,
    pub reviewed_at: String,
    pub question: String,
    pub answer: String,
    pub feedback: String,
    pub score: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn open_temp_db() -> (Db, tempfile::TempDir) {
        let dir = tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db"), dir.path()).unwrap();
        (db, dir)
    }

    #[test]
    fn add_and_retrieve_node() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("JWT authentication", 0.8, &Kind::Pattern, "Auth",
            "Stateless token auth", "test task", None, "", None).unwrap();

        let node = db.get_node("JWT authentication").unwrap().unwrap();
        assert_eq!(node.topic, "JWT authentication");
        assert_eq!(node.kind, Kind::Pattern);
        assert_eq!(node.domain, "Auth");
        assert_eq!(node.review_count, 1);
    }

    #[test]
    fn node_id_is_slugified() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("Redis TTL expiry", 0.8, &Kind::Implementation, "Database",
            "desc", "ctx", None, "", None).unwrap();

        // Lookup by original topic name should find it
        let node = db.get_node("Redis TTL expiry").unwrap().unwrap();
        assert_eq!(node.id, "redis-ttl-expiry");
    }

    #[test]
    fn repeated_review_increments_count() {
        let (db, _dir) = open_temp_db();
        for _ in 0..3 {
            db.add_or_update("SQL indexes", 0.9, &Kind::Concept, "Database",
                "desc", "ctx", None, "", None).unwrap();
        }
        let node = db.get_node("SQL indexes").unwrap().unwrap();
        assert_eq!(node.review_count, 3);
    }

    #[test]
    fn search_finds_substring_match() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("Redis TTL expiry", 0.8, &Kind::Concept, "Database",
            "desc", "ctx", None, "", None).unwrap();
        db.add_or_update("Redis pub/sub", 0.8, &Kind::Concept, "Database",
            "desc", "ctx", None, "", None).unwrap();
        db.add_or_update("JWT authentication", 0.8, &Kind::Pattern, "Auth",
            "desc", "ctx", None, "", None).unwrap();

        let results = db.search_nodes("redis").unwrap();
        assert_eq!(results.len(), 2);

        let results = db.search_nodes("jwt").unwrap();
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn delete_removes_node() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("JWT authentication", 0.8, &Kind::Pattern, "Auth",
            "desc", "ctx", None, "", None).unwrap();

        db.delete_node("jwt-authentication").unwrap();
        assert!(db.get_node("JWT authentication").unwrap().is_none());
    }

    #[test]
    fn summary_counts_correctly() {
        let (db, _dir) = open_temp_db();
        // Add one topic — starts at mastery=0.5 (no real quiz history) →
        // recall_now ≈ 0.5 → classified "stale", not "known". A topic only
        // becomes "known" after the user actually demonstrates recall via
        // `rocky review`.
        db.add_or_update("fresh topic", 0.9, &Kind::Concept, "Other",
            "desc", "ctx", None, "", None).unwrap();

        let (total, known, stale, _gaps) = db.summary().unwrap();
        assert_eq!(total, 1);
        assert_eq!(known, 0, "fresh topics aren't 'known' until a review confirms mastery");
        assert_eq!(stale, 1);

        // After a high-scoring review, mastery rises and topic flips to known.
        let n = db.get_node("fresh topic").unwrap().unwrap();
        db.record_quiz_review_full(&n.id, 1.0, "q", "a", "f").unwrap();
        let (_, known_after, _, _) = db.summary().unwrap();
        assert_eq!(known_after, 1);
    }

    #[test]
    fn session_get_set_round_trips() {
        let (db, _dir) = open_temp_db();
        assert!(db.session_get("missing_key").unwrap().is_none());

        db.session_set("quiz_streak", "5").unwrap();
        assert_eq!(db.session_get("quiz_streak").unwrap().as_deref(), Some("5"));

        db.session_set("quiz_streak", "6").unwrap();
        assert_eq!(db.session_get("quiz_streak").unwrap().as_deref(), Some("6"));
    }

    #[test]
    fn pkg_json_export_import_round_trip() {
        let (db, dir) = open_temp_db();
        db.add_or_update("JWT authentication", 0.8, &Kind::Pattern, "Auth",
            "Token auth", "test task", None, "", None).unwrap();
        db.add_or_update("SQL indexes", 0.7, &Kind::Concept, "Database",
            "Index desc", "other task", None, "", None).unwrap();

        let json_path = dir.path().join("pkg.json");
        db.export_pkg_json(&json_path).unwrap();
        assert!(json_path.exists());

        // Import into a fresh DB
        let (db2, _dir2) = open_temp_db();
        let count = db2.import_pkg_json(&json_path).unwrap();
        assert_eq!(count, 2);

        let node = db2.get_node("JWT authentication").unwrap().unwrap();
        assert_eq!(node.domain, "Auth");
    }

    #[test]
    fn set_domain_updates_existing_node() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("some topic", 0.8, &Kind::Concept, "",
            "desc", "ctx", None, "", None).unwrap();

        db.set_domain("some-topic", "Language").unwrap();
        let node = db.get_node("some topic").unwrap().unwrap();
        assert_eq!(node.domain, "Language");
    }

    /// Helper: insert a review row dated `day_offset` from today (negative = past).
    fn insert_review_on_day(db: &Db, node_id: &str, day_offset: i64) {
        use chrono::Duration;
        let day = chrono::Local::now().date_naive() + Duration::days(day_offset);
        let conn = db.connect().unwrap();
        conn.execute(
            "INSERT INTO reviews (node_id, reviewed_at, question, answer, feedback, score)
             VALUES (?1, ?2, '', '', '', 0.5)",
            rusqlite::params![node_id, day.to_string()],
        ).unwrap();
    }

    #[test]
    fn distinct_review_days_counts_unique_dates_only() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("topic-a", 0.8, &Kind::Concept, "", "d", "c", None, "", None).unwrap();
        let id = Db::node_id("topic-a");
        // Three reviews on the same day → 1 distinct day.
        insert_review_on_day(&db, &id, 0);
        insert_review_on_day(&db, &id, 0);
        insert_review_on_day(&db, &id, 0);
        assert_eq!(db.distinct_review_days().unwrap(), 1);
        // Add reviews on two earlier days → 3 distinct.
        insert_review_on_day(&db, &id, -1);
        insert_review_on_day(&db, &id, -3);
        assert_eq!(db.distinct_review_days().unwrap(), 3);
    }

    #[test]
    fn streak_zero_when_no_reviews() {
        let (db, _dir) = open_temp_db();
        assert_eq!(db.current_review_streak().unwrap(), 0);
    }

    #[test]
    fn streak_counts_consecutive_run_ending_today() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("topic-a", 0.8, &Kind::Concept, "", "d", "c", None, "", None).unwrap();
        let id = Db::node_id("topic-a");
        // 3 consecutive days ending today.
        for offset in [-2, -1, 0] {
            insert_review_on_day(&db, &id, offset);
        }
        assert_eq!(db.current_review_streak().unwrap(), 3);
    }

    #[test]
    fn streak_alive_with_yesterday_grace() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("topic-a", 0.8, &Kind::Concept, "", "d", "c", None, "", None).unwrap();
        let id = Db::node_id("topic-a");
        // Reviewed yesterday but not today — streak still alive (today is a grace day).
        insert_review_on_day(&db, &id, -2);
        insert_review_on_day(&db, &id, -1);
        assert_eq!(db.current_review_streak().unwrap(), 2);
    }

    #[test]
    fn streak_zero_when_last_review_older_than_yesterday() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("topic-a", 0.8, &Kind::Concept, "", "d", "c", None, "", None).unwrap();
        let id = Db::node_id("topic-a");
        // Last review was 2 days ago — streak is broken.
        insert_review_on_day(&db, &id, -3);
        insert_review_on_day(&db, &id, -2);
        assert_eq!(db.current_review_streak().unwrap(), 0);
    }

    #[test]
    fn streak_breaks_at_first_gap() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("topic-a", 0.8, &Kind::Concept, "", "d", "c", None, "", None).unwrap();
        let id = Db::node_id("topic-a");
        // Today, yesterday, then a gap, then earlier — streak is 2.
        insert_review_on_day(&db, &id, 0);
        insert_review_on_day(&db, &id, -1);
        // -2 is missing
        insert_review_on_day(&db, &id, -3);
        insert_review_on_day(&db, &id, -4);
        assert_eq!(db.current_review_streak().unwrap(), 2);
    }

    #[test]
    fn grace_period_applies_to_unreviewed_new_nodes() {
        use chrono::Duration;
        let (db, _dir) = open_temp_db();
        db.add_or_update("fresh-topic", 0.8, &Kind::Concept, "Auth", "d", "c", None, "repo1", None).unwrap();
        let n = db.get_node("fresh-topic").unwrap().unwrap();
        assert!(db.is_in_grace_period(&n), "unreviewed node created today should be in grace period");

        // Once reviewed, grace period ends immediately
        db.record_quiz_review_full(&n.id, 0.9, "q", "a", "f").unwrap();
        let n_after = db.get_node("fresh-topic").unwrap().unwrap();
        assert!(!db.is_in_grace_period(&n_after), "reviewed node is no longer in grace period");

        // Unreviewed node created 3 days ago (> 48h) is not in grace period
        let old_date = Local::now().date_naive() - Duration::days(3);
        db.add_or_update("old-unreviewed", 0.8, &Kind::Concept, "Auth", "d", "c", Some(old_date), "repo1", Some(old_date)).unwrap();
        let n_old = db.get_node("old-unreviewed").unwrap().unwrap();
        assert!(!db.is_in_grace_period(&n_old), "node older than 48h is no longer in grace period");
    }

    #[test]
    fn pkg_json_export_import_preserves_full_graph() {
        let (db, dir) = open_temp_db();
        db.add_or_update("JWT authentication", 0.8, &Kind::Pattern, "Auth",
            "Token auth", "test task", None, "my-repo", None).unwrap();
        db.add_or_update("SQL indexes", 0.7, &Kind::Concept, "Database",
            "Index desc", "other task", None, "my-repo", None).unwrap();

        db.set_canonical_qa("JWT authentication", "Why rotate?", "To bound compromise.", "Think TTL").unwrap();
        db.append_question("JWT authentication", QuestionBankItem {
            question: "What breaks when clock skew occurs?".into(),
            answer: "exp/nbf validation fails.".into(),
            clue: "Check NTP".into(),
            asked_count: 2,
        }).unwrap();
        db.record_topic_encounter("JWT authentication", "abc1234", "second-repo").unwrap();
        db.insert_edge(&Edge {
            id: "jwt-authentication-sql-indexes-implies".into(),
            source_id: "jwt-authentication".into(),
            target_id: "sql-indexes".into(),
            kind: EdgeKind::Implies,
            description: "Token revocation lookups require indexed columns.".into(),
            strength: 0.8,
            created_at: "2026-05-01".into(),
            last_fired: None,
            last_fired_session: None,
        }).unwrap();
        db.record_quiz_review_full("jwt-authentication", 0.95, "Q1", "A1", "Great").unwrap();

        let json_path = dir.path().join("pkg_full.json");
        db.export_pkg_json(&json_path).unwrap();

        let (db2, _dir2) = open_temp_db();
        let count = db2.import_pkg_json(&json_path).unwrap();
        assert_eq!(count, 2);

        let restored = db2.get_node("JWT authentication").unwrap().unwrap();
        assert_eq!(restored.canonical_question, "Why rotate?");
        assert_eq!(restored.question_bank.len(), 1);
        assert_eq!(restored.question_bank[0].asked_count, 2);
        assert!(restored.repos.contains(&"my-repo".to_string()));
        assert!(restored.repos.contains(&"second-repo".to_string()));
        assert_eq!(restored.source_commits, vec!["abc1234".to_string()]);

        let edges = db2.get_all_edges().unwrap();
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].description, "Token revocation lookups require indexed columns.");

        let reviews = db2.get_reviews("jwt-authentication").unwrap();
        assert_eq!(reviews.len(), 1);
        assert_eq!(reviews[0].answer, "A1");
    }

    #[test]
    fn drain_pending_diffs_respects_max_id() {
        let (db, _dir) = open_temp_db();
        let proj = "/tmp/fake-proj";
        db.queue_pending_diff(proj, "sha1", "msg1", "diff1").unwrap();
        db.queue_pending_diff(proj, "sha2", "msg2", "diff2").unwrap();

        let peeked = db.peek_pending_diffs(proj).unwrap();
        assert_eq!(peeked.len(), 2);
        let max_id = peeked.iter().map(|d| d.id).max().unwrap();

        // Simulate a third commit arriving while checkpoint is mid-flight
        db.queue_pending_diff(proj, "sha3", "msg3", "diff3").unwrap();

        let drained = db.drain_pending_diffs_up_to(proj, Some(max_id)).unwrap();
        assert_eq!(drained.len(), 2);

        let remaining = db.peek_pending_diffs(proj).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].commit_sha, "sha3");
    }

    #[test]
    fn pkg_json_round_trip_handles_discarded_nodes_and_lessons() {
        let (db, dir) = open_temp_db();
        db.add_or_update("Active Topic", 0.7, &Kind::Concept, "Systems", "Active", "ctx", None, "r1", None).unwrap();
        db.add_or_update("Discarded Topic", 0.6, &Kind::Concept, "Systems", "Old", "ctx", None, "r1", None).unwrap();
        db.record_quiz_review_full("discarded-topic", 0.8, "Q", "A", "Good").unwrap();
        db.discard_node("discarded-topic").unwrap();
        db.insert_lesson("active-topic", "https://example.com/chat", "claude", "raw transcript").unwrap();

        let json_path = dir.path().join("pkg_with_discarded.json");
        db.export_pkg_json(&json_path).unwrap();

        let (db2, _dir2) = open_temp_db();
        let count = db2.import_pkg_json(&json_path).unwrap();
        assert_eq!(count, 2);
        assert_eq!(db2.all_nodes().unwrap().len(), 1);
        assert_eq!(db2.discarded_nodes().unwrap().len(), 1);
        assert_eq!(db2.get_reviews("discarded-topic").unwrap().len(), 1);
        assert_eq!(db2.lessons_for_node("active-topic").unwrap().len(), 1);
    }

    #[test]
    fn merge_nodes_preserves_lessons_and_question_bank() {
        let (db, _dir) = open_temp_db();
        db.add_or_update("Keep Topic", 0.7, &Kind::Concept, "Systems", "Keep", "ctx1", None, "r1", None).unwrap();
        db.add_or_update("Dup Topic", 0.6, &Kind::Concept, "Systems", "Dup", "ctx2", None, "r2", None).unwrap();
        db.append_question("dup-topic", QuestionBankItem {
            question: "Q from dup?".into(),
            answer: "A from dup".into(),
            clue: "".into(),
            asked_count: 1,
        }).unwrap();
        db.insert_lesson("dup-topic", "", "chatgpt", "lesson body").unwrap();

        db.merge_nodes("keep-topic", "dup-topic").unwrap();

        assert!(db.get_node_by_id("dup-topic").unwrap().is_none());
        let kept = db.get_node_by_id("keep-topic").unwrap().unwrap();
        assert_eq!(kept.question_bank.len(), 1);
        assert_eq!(kept.question_bank[0].question, "Q from dup?");
        assert_eq!(db.lessons_for_node("keep-topic").unwrap().len(), 1);
    }
}
