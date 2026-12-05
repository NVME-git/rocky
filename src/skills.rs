use anyhow::{Context, Result};

use crate::local_log;

const SKILL_CHECKPOINT: &str = include_str!("../skills/rocky-checkpoint/SKILL.md");
const SKILL_QUIZ: &str = include_str!("../skills/rocky-quiz/SKILL.md");
const SKILL_PROMPTIQ_RESCORE: &str = include_str!("../skills/rocky-promptiq/SKILL.md");
const SKILL_BACKFILL: &str = include_str!("../skills/rocky-backfill/SKILL.md");
/// Umbrella skill that calls rocky-checkpoint then rocky-promptiq in
/// sequence. The recommended default for an interactive end-of-session
/// review; CI should still invoke the underlying skills directly so
/// failures stay isolated to their own queue.
const SKILL_REVIEW: &str = include_str!("../skills/rocky-review/SKILL.md");

const ALL_SKILLS: &[(&str, &str)] = &[
    ("rocky-checkpoint", SKILL_CHECKPOINT),
    ("rocky-quiz", SKILL_QUIZ),
    ("rocky-promptiq", SKILL_PROMPTIQ_RESCORE),
    ("rocky-backfill", SKILL_BACKFILL),
    ("rocky-review", SKILL_REVIEW),
];

fn detect_skill_target_dirs(workspace: bool, force_opencode: bool) -> Result<Vec<(String, std::path::PathBuf)>> {
    let home = dirs::home_dir().context("could not resolve home directory")?;
    let mut targets: Vec<(String, std::path::PathBuf)> = Vec::new();

    // 1. Antigravity / AGY (~/.gemini/config/skills)
    let gemini_dir = home.join(".gemini");
    if gemini_dir.exists() {
        targets.push(("agy".into(), gemini_dir.join("config").join("skills")));
    }

    // 2. Claude Code (~/.claude/skills)
    let claude_dir = home.join(".claude");
    if claude_dir.exists() {
        targets.push(("claude".into(), claude_dir.join("skills")));
    }

    // 3. OpenCode (~/.config/opencode/skills)
    let opencode_dir = home.join(".config").join("opencode");
    if opencode_dir.exists() || force_opencode {
        targets.push(("opencode".into(), opencode_dir.join("skills")));
    }

    // Fallback: if no global agent directory exists yet and workspace wasn't the only target,
    // default to ~/.claude/skills and ~/.gemini/config/skills so skills are ready.
    if targets.is_empty() && !workspace {
        targets.push(("claude".into(), claude_dir.join("skills")));
        targets.push(("agy".into(), gemini_dir.join("config").join("skills")));
    }

    // 4. Workspace-local (.agents/skills in repo root)
    let root = local_log::repo_root();
    if workspace || root.join(".agents").exists() {
        targets.push(("workspace".into(), root.join(".agents").join("skills")));
    }

    Ok(targets)
}

const SKILLS_VERSION_FILE: &str = ".rocky-skills-version";

pub fn install_universal_skills(workspace: bool, force_opencode: bool) -> Result<Vec<(bool, String)>> {
    let targets = detect_skill_target_dirs(workspace, force_opencode)?;
    let mut out = Vec::new();
    for (agent_label, base) in targets {
        std::fs::create_dir_all(&base)?;
        for (name, body) in ALL_SKILLS {
            let dir = base.join(name);
            std::fs::create_dir_all(&dir)?;
            let path = dir.join("SKILL.md");
            std::fs::write(&path, body)?;
            out.push((
                true,
                format!("installed skill ({agent_label}): {name} → {}", path.display()),
            ));
        }
        std::fs::write(base.join(SKILLS_VERSION_FILE), env!("CARGO_PKG_VERSION"))?;
    }
    Ok(out)
}

pub fn check_skills_version_in(
    base: &std::path::Path,
    expected_version: &str,
) -> Option<String> {
    if !base.join("rocky-checkpoint").exists() {
        return None;
    }
    let stamp_path = base.join(SKILLS_VERSION_FILE);
    match std::fs::read_to_string(&stamp_path) {
        Ok(raw) => {
            let ver = raw.trim();
            if ver == expected_version {
                None
            } else {
                Some(format!(
                    "Rocky skills in {} are v{ver} (binary is v{expected_version}) — run `rocky install skills` to update.",
                    base.display()
                ))
            }
        }
        Err(_) => Some(format!(
            "Rocky skills in {} have no version stamp (binary is v{expected_version}) — run `rocky install skills` to update.",
            base.display()
        )),
    }
}

pub fn check_skills_version_mismatches() -> Vec<String> {
    let expected = env!("CARGO_PKG_VERSION");
    let Ok(targets) = detect_skill_target_dirs(false, false) else {
        return Vec::new();
    };
    targets
        .into_iter()
        .filter_map(|(_, base)| check_skills_version_in(&base, expected))
        .collect()
}

pub fn uninstall_universal_skills(workspace: bool, force_opencode: bool) -> Result<Vec<(bool, String)>> {
    let targets = detect_skill_target_dirs(workspace, force_opencode)?;
    let mut out = Vec::new();
    for (agent_label, base) in targets {
        for (name, _) in ALL_SKILLS {
            let dir = base.join(name);
            if dir.exists() {
                std::fs::remove_dir_all(&dir)?;
                out.push((true, format!("removed skill ({agent_label}): {name}")));
            } else {
                out.push((false, format!("skill not present ({agent_label}): {name}")));
            }
        }
        let stamp = base.join(SKILLS_VERSION_FILE);
        if stamp.exists() {
            let _ = std::fs::remove_file(stamp);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skills_version_check_detects_missing_and_mismatched_stamps() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();

        // No rocky skills installed -> no warning
        assert!(check_skills_version_in(base, "0.2.0").is_none());

        // Skills present without stamp -> warning
        std::fs::create_dir_all(base.join("rocky-checkpoint")).unwrap();
        assert!(check_skills_version_in(base, "0.2.0").unwrap().contains("no version stamp"));

        // Older stamp -> warning
        std::fs::write(base.join(SKILLS_VERSION_FILE), "0.1.0\n").unwrap();
        assert!(check_skills_version_in(base, "0.2.0").unwrap().contains("v0.1.0"));

        // Matching stamp -> no warning
        assert!(check_skills_version_in(base, "0.1.0").is_none());
    }
}

// ── post-commit queue command ────────────────────────────────────────────────

