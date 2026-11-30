/// Per-project prompt log.
///
/// Stored in `.rocky` (SQLite) in the current working directory.
/// Only created when the project has Rocky hooks installed.
/// Prompts older than 24 hours are automatically deleted on every write.
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::Local;
use rusqlite::{Connection, params};

const LOG_FILE: &str = ".rocky";

/// Resolve the git repository top-level directory, falling back to the current working directory.
pub fn repo_root() -> PathBuf {
    if let Ok(out) = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                let p = PathBuf::from(&s);
                return p.canonicalize().unwrap_or(p);
            }
        }
    }
    std::env::current_dir()
        .and_then(|p| p.canonicalize())
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS prompts (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    prompt    TEXT NOT NULL,
    logged_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS queued_topics (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    topic       TEXT NOT NULL,
    kind        TEXT NOT NULL,
    description TEXT NOT NULL,
    context     TEXT NOT NULL,
    queued_at   TEXT NOT NULL
);
";

pub struct LocalLog {
    path: PathBuf,
}

impl LocalLog {
    /// Returns a LocalLog for the current repository if Rocky hooks are installed here.
    /// Returns None if this project hasn't opted in.
    pub fn open_if_configured() -> Option<Self> {
        if !is_hook_installed() {
            return None;
        }
        Some(Self { path: repo_root().join(LOG_FILE) })
    }

    /// Opens an existing `.rocky` log regardless of hook status (for `rocky logs`).
    pub fn open_existing() -> Option<Self> {
        let path = repo_root().join(LOG_FILE);
        if path.exists() { Some(Self { path }) } else { None }
    }

    fn connect(&self) -> Result<Connection> {
        let conn = Connection::open(&self.path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(conn)
    }

    /// Log a prompt and delete entries older than 24 hours.
    pub fn log_prompt(&self, prompt: &str) -> Result<()> {
        let conn = self.connect()?;
        let now = Local::now().naive_local().to_string();
        conn.execute(
            "INSERT INTO prompts (prompt, logged_at) VALUES (?, ?)",
            params![prompt, now],
        )?;
        // Auto-cleanup: delete anything older than 24 hours
        let cutoff = (Local::now() - chrono::Duration::hours(24))
            .naive_local()
            .to_string();
        conn.execute("DELETE FROM prompts WHERE logged_at < ?", params![cutoff])?;
        Ok(())
    }

    pub fn queue_topic(&self, topic: &str, kind: &str, description: &str, context: &str) -> Result<()> {
        let conn = self.connect()?;
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM queued_topics WHERE topic = ?)",
                params![topic],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if exists {
            return Ok(());
        }
        let now = Local::now().naive_local().to_string();
        conn.execute(
            "INSERT INTO queued_topics (topic, kind, description, context, queued_at)
             VALUES (?, ?, ?, ?, ?)",
            params![topic, kind, description, context, now],
        )?;
        Ok(())
    }

    pub fn get_queued_topics(&self) -> Result<Vec<(String, String, String, String)>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT topic, kind, description, context FROM queued_topics ORDER BY queued_at ASC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }

    pub fn remove_queued_topic(&self, topic: &str) -> Result<()> {
        let conn = self.connect()?;
        conn.execute("DELETE FROM queued_topics WHERE topic = ?", params![topic])?;
        Ok(())
    }

    /// Fetch prompts from the last N hours.
    pub fn recent_prompts(&self, hours: u32) -> Result<Vec<(String, String)>> {
        let conn = self.connect()?;
        let cutoff = (Local::now() - chrono::Duration::hours(hours as i64))
            .naive_local()
            .to_string();
        let mut stmt = conn.prepare(
            "SELECT prompt, logged_at FROM prompts WHERE logged_at >= ? ORDER BY logged_at DESC",
        )?;
        let rows = stmt
            .query_map(params![cutoff], |r| Ok((r.get(0)?, r.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(rows)
    }
}

const PROMPT_MARKER: &str = ".rocky-project";

/// Resolve the active `post-commit` hook path, supporting git worktrees,
/// submodules, and `core.hooksPath`.
pub fn git_post_commit_hook_path() -> PathBuf {
    let root = repo_root();
    if let Ok(out) = std::process::Command::new("git")
        .args(["rev-parse", "--git-path", "hooks/post-commit"])
        .current_dir(&root)
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                let p = PathBuf::from(&s);
                return if p.is_absolute() { p } else { root.join(p) };
            }
        }
    }
    root.join(".git/hooks/post-commit")
}

/// Returns true if this project has opted in to Rocky prompt logging.
/// Either via the git post-commit hook or via the lightweight `.rocky-project` marker.
pub fn is_hook_installed() -> bool {
    let root = repo_root();
    if root.join(PROMPT_MARKER).exists() || Path::new(PROMPT_MARKER).exists() {
        return true;
    }
    let hook = git_post_commit_hook_path();
    if !hook.exists() {
        return false;
    }
    std::fs::read_to_string(hook)
        .map(|s| s.contains("rocky"))
        .unwrap_or(false)
}

/// Create `.rocky-project` marker to opt this project in to prompt logging.
pub fn install_prompt_marker() -> anyhow::Result<(bool, String)> {
    let root = repo_root();
    let marker = root.join(PROMPT_MARKER);
    if marker.exists() {
        return Ok((false, "prompt logging already enabled for this project".into()));
    }
    std::fs::write(&marker, "")?;
    ensure_gitignored()?;
    ensure_marker_gitignored()?;
    Ok((true, "prompt logging enabled for this project".into()))
}

/// Remove `.rocky-project` marker.
pub fn uninstall_prompt_marker() -> anyhow::Result<(bool, String)> {
    let root = repo_root();
    let path = root.join(PROMPT_MARKER);
    if !path.exists() {
        return Ok((false, "prompt logging not enabled for this project".into()));
    }
    std::fs::remove_file(path)?;
    Ok((true, "prompt logging disabled for this project".into()))
}

fn ensure_gitignore_entries(entries: &[&str]) -> Result<()> {
    let gitignore = repo_root().join(".gitignore");
    let existing = if gitignore.exists() {
        std::fs::read_to_string(&gitignore)?
    } else {
        String::new()
    };
    let mut missing: Vec<&str> = Vec::new();
    for entry in entries {
        if !existing.lines().any(|l| l.trim() == *entry) {
            missing.push(entry);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let mut updated = existing.trim_end().to_string();
    for entry in missing {
        if !updated.is_empty() {
            updated.push('\n');
        }
        updated.push_str(entry);
    }
    updated.push('\n');
    std::fs::write(&gitignore, updated)?;
    Ok(())
}

fn ensure_marker_gitignored() -> anyhow::Result<()> {
    ensure_gitignore_entries(&[PROMPT_MARKER])
}

/// Ensures `.rocky` and its SQLite WAL/SHM sidecars are listed in `.gitignore`.
/// Creates `.gitignore` if absent.
pub fn ensure_gitignored() -> Result<()> {
    ensure_gitignore_entries(&[".rocky", ".rocky-wal", ".rocky-shm"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_topic_deduplicates_by_topic_name() {
        let dir = tempfile::tempdir().unwrap();
        let log = LocalLog { path: dir.path().join(".rocky") };
        log.queue_topic("WAL Mode", "concept", "desc1", "ctx1").unwrap();
        log.queue_topic("WAL Mode", "concept", "desc2", "ctx2").unwrap();
        let items = log.get_queued_topics().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].0, "WAL Mode");
    }
}
