use anyhow::{Context, Result};

use crate::local_log;

fn rocky_bin_path() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "rocky".into())
}


const ROCKY_HOOK_START: &str = "# rocky-managed-start";
const ROCKY_HOOK_END: &str = "# rocky-managed-end";
const ROCKY_HOOK_VERSION_PREFIX: &str = "# rocky-hook-version: ";
pub const ROCKY_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Extract the `# rocky-hook-version: <ver>` stamp from a hook script, if present.
pub fn parse_hook_version(contents: &str) -> Option<&str> {
    contents.lines().find_map(|line| {
        line.trim()
            .strip_prefix(ROCKY_HOOK_VERSION_PREFIX)
            .map(str::trim)
            .filter(|v| !v.is_empty())
    })
}

/// Check if the current git repo's `post-commit` hook references Rocky with a
/// missing or mismatched version compared to the running binary.
pub fn check_git_hook_version() -> Option<String> {
    let root = local_log::repo_root();
    let hook_path = local_log::git_post_commit_hook_path();
    check_git_hook_version_in(&root, &hook_path, ROCKY_VERSION)
}

pub fn check_git_hook_version_in(
    root: &std::path::Path,
    hook_path: &std::path::Path,
    expected_version: &str,
) -> Option<String> {
    if !root.join(".git").exists() || !hook_path.exists() {
        return None;
    }
    let contents = std::fs::read_to_string(hook_path).ok()?;
    if !contents.contains("rocky") {
        return None;
    }
    match parse_hook_version(&contents) {
        Some(ver) if ver == expected_version => None,
        Some(ver) => Some(format!(
            "Git post-commit hook in {} is v{ver} (binary is v{expected_version}) — run `rocky install git` to update.",
            root.display()
        )),
        None => Some(format!(
            "Git post-commit hook in {} has no version stamp (binary is v{expected_version}) — run `rocky install git` to update.",
            root.display()
        )),
    }
}

fn shell_quote_path(p: &str) -> String {
    if p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':')) {
        p.to_string()
    } else {
        format!("'{}'", p.replace('\'', "'\\''"))
    }
}

pub fn uninstall_git_hook() -> Result<(bool, String)> {
    let hook_path = local_log::git_post_commit_hook_path();
    if !hook_path.exists() {
        return Ok((false, "no hook found".into()));
    }
    let content = std::fs::read_to_string(&hook_path)?;
    if !content.contains(ROCKY_HOOK_START) && !content.contains("rocky post-commit") && !content.contains("rocky diff") {
        return Ok((false, "hook not managed by Rocky".into()));
    }

    let mut out_lines = Vec::new();
    let mut inside_block = false;
    for line in content.lines() {
        if line.trim() == ROCKY_HOOK_START {
            inside_block = true;
            continue;
        }
        if line.trim() == ROCKY_HOOK_END {
            inside_block = false;
            continue;
        }
        if inside_block {
            continue;
        }
        // Legacy unmanaged single-line installs
        let t = line.trim();
        if t.ends_with("rocky post-commit") || t.ends_with("rocky diff") {
            continue;
        }
        out_lines.push(line);
    }

    let cleaned = out_lines.join("\n");
    if cleaned.trim().is_empty() || cleaned.trim() == "#!/bin/sh" {
        std::fs::remove_file(&hook_path)?;
    } else {
        std::fs::write(&hook_path, format!("{cleaned}\n"))?;
    }
    Ok((true, "git post-commit hook removed".into()))
}

fn claude_settings_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".claude").join("settings.json"))
}

fn gemini_hooks_path() -> Option<std::path::PathBuf> {
    dirs::home_dir().map(|h| h.join(".gemini").join("config").join("hooks.json"))
}

fn read_json_object_strict(path: &std::path::Path) -> Result<serde_json::Value> {
    if !path.exists() {
        return Ok(serde_json::json!({}));
    }
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading {}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let val: serde_json::Value = serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not valid JSON — refusing to overwrite it; please fix syntax errors and retry",
            path.display()
        )
    })?;
    if !val.is_object() {
        anyhow::bail!("{} must be a JSON object", path.display());
    }
    Ok(val)
}

fn write_json_atomic(path: &std::path::Path, val: &serde_json::Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.rocky-tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(val)?)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn format_hook_command(bin: &str) -> String {
    if bin.contains(char::is_whitespace) {
        let escaped = bin.replace('"', "\\\"");
        format!("\"{escaped}\" hook")
    } else {
        format!("{bin} hook")
    }
}

fn is_rocky_hook_cmd(c: &str, expected: &str) -> bool {
    c == expected
        || c == "rocky hook"
        || c.ends_with("/rocky hook")
        || c.ends_with("\\rocky.exe hook")
        || c.ends_with("/rocky\" hook")
        || c.ends_with("\\rocky.exe\" hook")
}

pub fn install_agent_hook() -> Result<(bool, String)> {
    let mut msgs = Vec::new();
    let mut any_installed = false;

    // Use the resolved binary path so the hook works regardless of shell PATH
    let rocky_bin = rocky_bin_path();
    let cmd = format_hook_command(&rocky_bin);

    // 1. Antigravity / AGY (~/.gemini/config/hooks.json)
    if let Some(gemini_hooks) = gemini_hooks_path()
        && let Some(parent) = gemini_hooks.parent()
            && (parent.exists() || dirs::home_dir().map(|h| h.join(".gemini").exists()).unwrap_or(false)) {
                let mut hooks_obj = read_json_object_strict(&gemini_hooks)?;

                let rocky_entry = hooks_obj
                    .as_object_mut()
                    .map(|obj| obj.entry("rocky-promptiq").or_insert(serde_json::json!({})));

                if let Some(rocky_val) = rocky_entry {
                    let pre_inv = rocky_val
                        .as_object_mut()
                        .map(|obj| obj.entry("PreInvocation").or_insert(serde_json::json!([])));

                    if let Some(arr_val) = pre_inv
                        && let Some(arr) = arr_val.as_array_mut() {
                            let already = arr.iter().any(|v| {
                                v.get("command")
                                    .and_then(|c| c.as_str())
                                    .map(|c| is_rocky_hook_cmd(c, &cmd))
                                    .unwrap_or(false)
                            });
                            if !already {
                                arr.push(serde_json::json!({
                                    "type": "command",
                                    "command": cmd
                                }));
                                write_json_atomic(&gemini_hooks, &hooks_obj)?;
                                msgs.push(format!("Antigravity hook installed → {}", gemini_hooks.display()));
                                any_installed = true;
                            } else {
                                msgs.push("Antigravity hook already installed".into());
                            }
                        }
                }
            }

    // 2. Claude Code (~/.claude/settings.json)
    if let Some(claude_path) = claude_settings_path() {
        let parent = claude_path.parent();
        if parent.map(|p| p.exists()).unwrap_or(false) || dirs::home_dir().map(|h| h.join(".claude").exists()).unwrap_or(false) {
            let mut settings = read_json_object_strict(&claude_path)?;

            let hooks = settings
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("settings.json is not a JSON object"))?
                .entry("hooks")
                .or_insert(serde_json::json!({}));

            let submit = hooks
                .as_object_mut()
                .ok_or_else(|| anyhow::anyhow!("hooks is not a JSON object"))?
                .entry("UserPromptSubmit")
                .or_insert(serde_json::json!([]));

            let arr = submit
                .as_array_mut()
                .ok_or_else(|| anyhow::anyhow!("UserPromptSubmit is not an array"))?;

            let already = arr.iter().any(|v| {
                let in_nested = v.get("hooks")
                    .and_then(|h| h.as_array())
                    .map(|hooks| hooks.iter().any(|h| {
                        h.get("command").and_then(|c| c.as_str())
                            .map(|c| is_rocky_hook_cmd(c, &cmd))
                            .unwrap_or(false)
                    }))
                    .unwrap_or(false);
                let in_flat = v.get("command").and_then(|c| c.as_str())
                    .map(|c| is_rocky_hook_cmd(c, &cmd))
                    .unwrap_or(false);
                in_nested || in_flat
            });

            if !already {
                let entry = serde_json::json!({
                    "hooks": [{"command": cmd, "type": "command"}]
                });
                arr.push(entry);

                write_json_atomic(&claude_path, &settings)?;
                msgs.push(format!("Claude hook installed → {}", claude_path.display()));
                any_installed = true;
            } else {
                msgs.push("Claude hook already installed".into());
            }
        }
    }

    if msgs.is_empty() {
        Ok((false, "no supported agent configurations found to install hook".into()))
    } else {
        Ok((any_installed, msgs.join("; ")))
    }
}

pub fn uninstall_agent_hook() -> Result<(bool, String)> {
    let mut msgs = Vec::new();
    let mut any_removed = false;

    // 1. Antigravity / AGY
    if let Some(gemini_hooks) = gemini_hooks_path()
        && gemini_hooks.exists() {
            let mut hooks_obj = read_json_object_strict(&gemini_hooks)?;
            let removed = hooks_obj
                .as_object_mut()
                .map(|obj| obj.remove("rocky-promptiq").is_some())
                .unwrap_or(false);
            if removed {
                write_json_atomic(&gemini_hooks, &hooks_obj)?;
                msgs.push(format!("Antigravity hook removed from {}", gemini_hooks.display()));
                any_removed = true;
            }
        }

    // 2. Claude Code
    if let Some(path) = claude_settings_path()
        && path.exists() {
            let mut settings = read_json_object_strict(&path)?;

            let removed = if let Some(arr) = settings
                .get_mut("hooks")
                .and_then(|h| h.get_mut("UserPromptSubmit"))
                .and_then(|v| v.as_array_mut())
            {
                let before = arr.len();
                arr.retain(|v| {
                    let is_flat = v.get("command")
                        .and_then(|c| c.as_str())
                        .map(|c| is_rocky_hook_cmd(c, "rocky hook"))
                        .unwrap_or(false);
                    let is_nested = v.get("hooks")
                        .and_then(|h| h.as_array())
                        .map(|hooks| hooks.iter().any(|h| {
                            h.get("command").and_then(|c| c.as_str())
                                .map(|c| is_rocky_hook_cmd(c, "rocky hook"))
                                .unwrap_or(false)
                        }))
                        .unwrap_or(false);
                    !is_flat && !is_nested
                });
                arr.len() < before
            } else {
                false
            };

            if removed {
                write_json_atomic(&path, &settings)?;
                msgs.push("Claude hook removed".into());
                any_removed = true;
            }
        }

    if msgs.is_empty() {
        Ok((false, "agent hook settings not found".into()))
    } else {
        Ok((any_removed, msgs.join("; ")))
    }
}

/// Like install_git_hook but uses queue-mode (`rocky post-commit`) so commits
/// stay fast and the Stop hook handles enrichment in one batch at session end.
/// Install the git post-commit hook in queue mode — every commit silently
/// enqueues its diff for the `/rocky-checkpoint` skill to drain at session
/// end. No LLM call from the hook itself, so it's safe to run as a default.
///
/// If a legacy `rocky diff` hook is already present (the pre-queue interactive
/// path), it's transparently replaced with the queue-mode invocation so users
/// who installed earlier versions get fixed by re-running `rocky install`.
pub fn install_git_hook() -> Result<(bool, String)> {
    let root = local_log::repo_root();
    if !root.join(".git").exists() {
        return Ok((false, "not a git repository".into()));
    }
    let hook_path = local_log::git_post_commit_hook_path();
    let bin = rocky_bin_path();
    let quoted_bin = shell_quote_path(&bin);
    let cmd = format!("{quoted_bin} post-commit");
    let block = format!(
        "{ROCKY_HOOK_START}\n{ROCKY_HOOK_VERSION_PREFIX}{ROCKY_VERSION}\n{cmd}\n{ROCKY_HOOK_END}\n"
    );

    if hook_path.exists() {
        let existing = std::fs::read_to_string(&hook_path)?;
        if existing.contains(ROCKY_HOOK_START) || existing.contains("rocky post-commit") {
            if parse_hook_version(&existing) == Some(ROCKY_VERSION) {
                return Ok((false, format!("queue-mode git hook already up to date (v{ROCKY_VERSION})")));
            }
            // Refresh managed block (or unversioned post-commit line) with the current version stamp.
            let updated = if let (Some(s), Some(e)) =
                (existing.find(ROCKY_HOOK_START), existing.find(ROCKY_HOOK_END))
                && s < e
            {
                let after_end = e + ROCKY_HOOK_END.len();
                let tail = existing[after_end..].strip_prefix('\n').unwrap_or(&existing[after_end..]);
                format!("{}{block}{tail}", &existing[..s])
            } else {
                let mut kept: Vec<&str> = existing
                    .lines()
                    .filter(|l| !l.contains("rocky post-commit"))
                    .collect();
                let mut out = kept.join("\n");
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&block);
                let _ = &mut kept;
                out
            };
            std::fs::write(&hook_path, updated)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755));
            }
            local_log::ensure_gitignored()?;
            return Ok((true, format!("git hook updated to v{ROCKY_VERSION}")));
        }
        // Replace any prior `rocky diff` invocation with the managed queue block
        if existing.contains("rocky diff") || existing.contains(&format!("{bin} diff")) {
            let block_no_nl = block.trim_end_matches('\n');
            let updated = existing
                .replace(&format!("{bin} diff"), block_no_nl)
                .replace("rocky diff", block_no_nl);
            std::fs::write(&hook_path, updated)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755));
            }
            local_log::ensure_gitignored()?;
            return Ok((true, "git hook upgraded from legacy `rocky diff` to queue mode".into()));
        }
        let appended = format!("{}\n{block}", existing.trim_end());
        std::fs::write(&hook_path, appended)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755));
        }
    } else {
        if let Some(parent) = hook_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&hook_path, format!("#!/bin/sh\n{block}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    local_log::ensure_gitignored()?;
    Ok((true, "git post-commit hook installed in queue mode".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_version_check_detects_missing_and_mismatched_stamps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
        let hook = root.join(".git/hooks/post-commit");

        // Legacy unversioned rocky hook
        std::fs::write(&hook, "#!/bin/sh\nrocky diff\n").unwrap();
        assert!(check_git_hook_version_in(root, &hook, "0.2.0").unwrap().contains("no version stamp"));

        // Older versioned hook
        std::fs::write(
            &hook,
            "#!/bin/sh\n# rocky-managed-start\n# rocky-hook-version: 0.1.0\nrocky post-commit\n# rocky-managed-end\n",
        )
        .unwrap();
        assert!(check_git_hook_version_in(root, &hook, "0.2.0").unwrap().contains("v0.1.0"));

        // Matching version -> no warning
        assert!(check_git_hook_version_in(root, &hook, "0.1.0").is_none());
    }
}

// ── skill-facing CLI primitives ──────────────────────────────────────────────
//
// These commands exist for the rocky-checkpoint and rocky-quiz agent skills.
// They are pure storage/lookup wrappers — no LLM calls — so the agent (which is
// already running and has full context) does the thinking, and Rocky just records
// the result.

