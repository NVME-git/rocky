use anyhow::Result;

use crate::local_log;

pub const MAX_DIFF_CHARS: usize = 12_000;

pub fn read_diff(git_ref: Option<&str>, staged: bool) -> Result<(String, String)> {
    // Returns (commit_msg, diff_text)
    use std::process::Command;

    if staged {
        let diff = Command::new("git").args(["diff", "--cached"]).output()?;
        let msg = Command::new("git")
            .args(["diff", "--cached", "--stat"])
            .output()?;
        return Ok((
            String::from_utf8_lossy(&msg.stdout).trim().to_string(),
            truncate_diff(&String::from_utf8_lossy(&diff.stdout)),
        ));
    }

    // Get commit message
    let commit_msg = match git_ref {
        Some(r) => {
            let out = Command::new("git")
                .args(["log", "-1", "--pretty=%B", r])
                .output()?;
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        None => {
            let out = Command::new("git")
                .args(["log", "-1", "--pretty=%B"])
                .output()?;
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
    };

    // Get diff (fall back to `git show` on single-commit repos where HEAD~1 doesn't exist)
    let diff_out = match git_ref {
        Some(r) => Command::new("git").args(["diff", r, "HEAD"]).output()?,
        None => {
            let out = Command::new("git").args(["diff", "HEAD~1", "HEAD"]).output()?;
            if out.status.success() {
                out
            } else {
                Command::new("git").args(["show", "--format=", "HEAD"]).output()?
            }
        }
    };

    let diff = String::from_utf8_lossy(&diff_out.stdout).to_string();
    if diff.trim().is_empty() {
        anyhow::bail!("No diff found. Make sure there is at least one commit, or use --staged for staged changes.");
    }

    Ok((commit_msg, truncate_diff(&diff)))
}

/// Safe UTF-8 prefix slice of at most `max_chars` Unicode scalar values.
pub fn safe_prefix(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

pub fn truncate_diff(diff: &str) -> String {
    // Find the byte position of the (MAX_DIFF_CHARS + 1)th char. char_indices
    // always yields valid char boundaries, so slicing at one is safe even if
    // the diff contains multi-byte chars (e.g. box-drawing glyphs in commit
    // messages — was a real panic source).
    let cut = match diff.char_indices().nth(MAX_DIFF_CHARS) {
        Some((byte_pos, _)) => byte_pos,
        None => return diff.to_string(),  // diff fits — return whole
    };
    let truncated = &diff[..cut];
    let end = truncated.rfind('\n').unwrap_or(cut);
    format!(
        "{}\n\n[... diff truncated at {MAX_DIFF_CHARS} chars ...]",
        &diff[..end]
    )
}

pub fn project_path_str() -> Result<String> {
    Ok(local_log::repo_root()
        .to_string_lossy()
        .to_string())
}

pub fn project_repo_name() -> String {
    local_log::repo_root()
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}


pub fn detect_repo_name() -> String {
    use std::process::Command;
    if let Ok(out) = Command::new("git").args(["remote", "get-url", "origin"]).output()
        && out.status.success() {
            let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let name = url.trim_end_matches(".git")
                .rsplit('/')
                .next()
                .or_else(|| url.trim_end_matches(".git").rsplit(':').next()
                    .and_then(|s| s.split('/').next_back()))
                .unwrap_or("")
                .to_string();
            if !name.is_empty() { return name; }
        }
    if let Ok(out) = Command::new("git").args(["rev-parse", "--show-toplevel"]).output()
        && out.status.success() {
            let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if let Some(name) = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()) {
                return name.to_string();
            }
        }
    std::env::current_dir()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| "unknown".to_string())
}

/// Get the date of a specific commit SHA.
pub fn commit_date(sha: &str) -> Option<chrono::NaiveDate> {
    use std::process::Command;
    let out = Command::new("git").args(["log", "-1", "--date=short", "--format=%ad", sha]).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    chrono::NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()
}

/// Get the date of the HEAD commit.
pub fn head_commit_date() -> Option<chrono::NaiveDate> {
    commit_date("HEAD")
}

pub fn recent_commit_messages(limit: usize) -> Vec<String> {
    let output = std::process::Command::new("git")
        .args(["log", &format!("-{limit}"), "--pretty=format:%s"])
        .output()
        .ok();
    match output {
        Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .map(|s| s.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

