/// Session tracking — daily quiz budget and cool-down window.
use anyhow::Result;
use chrono::{DateTime, Duration, Local, Utc};

use crate::db::Db;

pub struct Session {
    db: Db,
    pub daily_budget: u32,
    pub min_gap_minutes: u32,
}

impl Session {
    pub fn new(db: Db, daily_budget: u32, min_gap_minutes: u32) -> Self {
        Self { db, daily_budget, min_gap_minutes }
    }

    pub fn budget_remaining(&self) -> Result<u32> {
        let today = Local::now().date_naive().to_string();
        let last_reset = self.db.session_get("budget_reset_date")?;
        if last_reset.as_deref() != Some(&today) {
            self.db.session_set("budget_reset_date", &today)?;
            self.db.session_set("budget_used", "0")?;
            return Ok(self.daily_budget);
        }
        let used: u32 = self.db.session_get("budget_used")?
            .unwrap_or_default()
            .parse()
            .unwrap_or(0);
        Ok(self.daily_budget.saturating_sub(used))
    }

    pub fn record_quiz(&self) -> Result<()> {
        let today = Local::now().date_naive().to_string();
        let last_reset = self.db.session_get("budget_reset_date")?;
        let used: u32 = if last_reset.as_deref() != Some(&today) {
            self.db.session_set("budget_reset_date", &today)?;
            0
        } else {
            self.db.session_get("budget_used")?
                .unwrap_or_default()
                .parse()
                .unwrap_or(0)
        };
        self.db.session_set("budget_used", &(used + 1).to_string())?;
        // Store UTC RFC3339 so DST transitions never skew cooldown duration.
        self.db.session_set("last_quiz_at", &Utc::now().to_rfc3339())?;
        self.db.increment_total_quizzes()?;
        Ok(())
    }

    fn elapsed_since_last_quiz(&self) -> Result<Option<Duration>> {
        let Some(last) = self.db.session_get("last_quiz_at")? else {
            return Ok(None);
        };
        if let Ok(dt) = DateTime::parse_from_rfc3339(&last) {
            return Ok(Some(Utc::now().signed_duration_since(dt.with_timezone(&Utc))));
        }
        // Legacy naive local format fallback
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&last, "%Y-%m-%d %H:%M:%S%.f") {
            return Ok(Some(Local::now().naive_local() - dt));
        }
        Ok(None)
    }

    pub fn cool_down_active(&self) -> Result<bool> {
        if let Some(elapsed) = self.elapsed_since_last_quiz()? {
            if elapsed < Duration::zero() {
                // Clock rolled back — don't permanently lock out quizzes.
                return Ok(false);
            }
            return Ok(elapsed < Duration::minutes(self.min_gap_minutes as i64));
        }
        Ok(false)
    }

    pub fn minutes_until_ready(&self) -> Result<i64> {
        if let Some(elapsed) = self.elapsed_since_last_quiz()? {
            if elapsed < Duration::zero() {
                return Ok(0);
            }
            let remaining = Duration::minutes(self.min_gap_minutes as i64) - elapsed;
            let secs = remaining.num_seconds();
            if secs <= 0 {
                return Ok(0);
            }
            return Ok((secs + 59) / 60);
        }
        Ok(0)
    }

    /// Returns (allowed, reason_if_blocked). Enforces both cooldown and daily budget.
    /// Use for automatic triggers (git hooks, Claude Code hook).
    pub fn can_quiz(&self) -> Result<(bool, String)> {
        if self.cool_down_active()? {
            let mins = self.minutes_until_ready()?;
            return Ok((false, format!("cool-down active — Rocky ready again in ~{mins}m")));
        }
        if self.budget_remaining()? == 0 {
            return Ok((false, format!("daily quiz budget reached ({}/day) — resets tomorrow", self.daily_budget)));
        }
        Ok((true, String::new()))
    }

    /// Always allows quizzing — no cooldown, no budget cap.
    /// Use when the user explicitly invokes Rocky, since they're choosing to learn.
    pub fn can_quiz_manual(&self) -> Result<(bool, String)> {
        Ok((true, String::new()))
    }

    /// Call once at the start of a quiz session to update the streak counter.
    /// Returns the new streak value.
    pub fn update_streak(&self) -> Result<u32> {
        let today = Local::now().date_naive().to_string();
        let yesterday = (Local::now().date_naive() - Duration::days(1)).to_string();
        let last_date = self.db.session_get("last_quiz_date")?;
        let current: u32 = self.db.session_get("quiz_streak")?
            .unwrap_or_default().parse().unwrap_or(0);
        let new_streak = match last_date.as_deref() {
            Some(d) if d == today     => current,       // already counted today
            Some(d) if d == yesterday => current + 1,   // consecutive day
            _                         => 1,             // first time or broken
        };
        self.db.session_set("last_quiz_date", &today)?;
        self.db.session_set("quiz_streak", &new_streak.to_string())?;
        Ok(new_streak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_session(budget: u32, gap: u32) -> (Session, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("g.db"), &dir.path().join("pkg")).unwrap();
        (Session::new(db, budget, gap), dir)
    }

    #[test]
    fn record_quiz_resets_stale_day_budget_before_incrementing() {
        let (sess, _dir) = temp_session(5, 30);
        // Simulate yesterday's exhausted budget
        sess.db.session_set("budget_reset_date", "2020-01-01").unwrap();
        sess.db.session_set("budget_used", "5").unwrap();

        // Recording a manual quiz today should reset to 0 then increment to 1 (leaving 4)
        sess.record_quiz().unwrap();
        assert_eq!(sess.budget_remaining().unwrap(), 4);
    }

    #[test]
    fn cooldown_active_and_rounds_minutes_up() {
        let (sess, _dir) = temp_session(5, 30);
        assert!(!sess.cool_down_active().unwrap());
        sess.record_quiz().unwrap();
        assert!(sess.cool_down_active().unwrap());
        assert!(sess.minutes_until_ready().unwrap() >= 1);
    }
}
