mod edges;
mod export;
mod lessons;
mod nodes;
mod queue;
mod reviews;

/// SQLite-backed PKG storage.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{Local, NaiveDate};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::fsrs;
use crate::node::{Kind, Node, QuestionBankItem};

// ── Edge types ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum EdgeKind {
    Implies,
    DependsOn,
    ConflictsWith,
    PartOf,
}

impl EdgeKind {
    #[allow(clippy::should_implement_trait)]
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
    conn: std::sync::Arc<std::sync::Mutex<Connection>>,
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
        let raw_conn = Connection::open(path)
            .with_context(|| format!("opening {:?}", path))?;
        raw_conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL;",
        )?;
        let db = Self {
            path: path.to_path_buf(),
            pkg_dir: pkg_dir.to_path_buf(),
            conn: std::sync::Arc::new(std::sync::Mutex::new(raw_conn)),
        };
        db.init()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&db.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(db)
    }

    fn connect(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        Ok(self.conn.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn init(&self) -> Result<()> {
        let conn = self.connect()?;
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


    // ── summary ───────────────────────────────────────────────────────────────

    pub fn summary(&self) -> Result<(usize, usize, usize, usize)> {
        let nodes = self.all_nodes()?;
        let scores_map = self.all_recent_review_scores(3)?;
        // Exclude taxonomy skeleton nodes from all user-facing counts
        let nodes: Vec<_> = nodes.into_iter().filter(|n| !n.kind.is_domain()).collect();
        let total = nodes.len();
        let mut known = 0usize;
        let mut stale = 0usize;
        for n in &nodes {
            let scores = scores_map.get(&n.id).map(Vec::as_slice).unwrap_or(&[]);
            let (_, _, recall) = Self::node_recall_with_scores(n, scores);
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
