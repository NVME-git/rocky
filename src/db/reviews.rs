use anyhow::{Context, Result};
use chrono::{Local, NaiveDate};
use rusqlite::params;

use crate::fsrs;
use crate::node::Node;

use super::Db;

use super::{IqSnapshot, Review};

impl Db {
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
        let now = Local::now().naive_local().to_string();
        let conn = self.connect()?;
        conn.execute_batch("BEGIN IMMEDIATE")?;
        let res = (|| -> Result<()> {
            conn.execute(
                "UPDATE nodes SET stability = ?1, difficulty = ?2, last_reviewed = ?3,
                 review_count = review_count + 1 WHERE id = ?4",
                params![new_s, new_d, today, node_id],
            )?;
            conn.execute(
                "INSERT INTO reviews (node_id, question, answer, feedback, score, reviewed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![node_id, question, answer, feedback, score, now],
            )?;
            Ok(())
        })();
        match res {
            Ok(()) => conn.execute_batch("COMMIT")?,
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(e);
            }
        }
        let new_r = fsrs::retrievability(new_s, Local::now().date_naive());
        Ok(new_r)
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

    /// Batch-fetch the last `limit_per_node` review scores (oldest first) for all nodes
    /// in a single query, eliminating N+1 lookups in `summary()` and `build_data_json()`.
    pub fn all_recent_review_scores(
        &self,
        limit_per_node: usize,
    ) -> Result<std::collections::HashMap<String, Vec<f64>>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT node_id, score FROM (
                 SELECT node_id, score, id,
                        ROW_NUMBER() OVER (PARTITION BY node_id ORDER BY id DESC) AS rn
                 FROM reviews
             )
             WHERE rn <= ?1
             ORDER BY node_id, id ASC",
        )?;
        let mut map: std::collections::HashMap<String, Vec<f64>> = std::collections::HashMap::new();
        let rows = stmt.query_map(params![limit_per_node as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        })?;
        for row in rows {
            let (node_id, score) = row?;
            map.entry(node_id).or_default().push(score);
        }
        Ok(map)
    }

    /// Combined recall metric using pre-fetched review scores.
    pub fn node_recall_with_scores(node: &Node, scores: &[f64]) -> (f64, f64, f64) {
        let r = fsrs::retrievability(node.stability, node.last_reviewed);
        let m = fsrs::mastery(scores);
        let recall = fsrs::recall_now(r, m);
        (r, m, recall)
    }

    /// Combined recall metric for a node: retrievability × mastery.
    /// Use this anywhere you previously called `fsrs::classify(fsrs::retrievability(...))`.
    /// Returns (retrievability, mastery, recall_now) so callers can show all three.
    pub fn node_recall(&self, node: &Node) -> (f64, f64, f64) {
        let scores = self.recent_review_scores(&node.id, 3).unwrap_or_default();
        Self::node_recall_with_scores(node, &scores)
    }

    /// Grace-period check using pre-fetched review scores.
    pub fn is_in_grace_period_with_scores(node: &Node, scores: &[f64]) -> bool {
        if node.kind.is_domain() {
            return false;
        }
        let days = (Local::now().date_naive() - node.created_at).num_days();
        if days > 2 {
            return false;
        }
        scores.is_empty()
    }

    /// Returns true if the node is within the 48-hour grace period (created within
    /// the last 2 calendar days) AND has not yet been reviewed by the user.
    /// Grace-period nodes remain eligible for review in `due`, but do not drag down
    /// Rocky IQ until either 48 hours pass or the user completes a review.
    #[allow(dead_code)]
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


    /// Batch-fetch all reviews grouped by `node_id` in a single query.
    pub fn all_reviews_grouped(&self) -> Result<std::collections::HashMap<String, Vec<Review>>> {
        let conn = self.connect()?;
        let mut stmt = conn.prepare(
            "SELECT node_id, reviewed_at, question, answer, feedback, score
             FROM reviews ORDER BY node_id, id ASC",
        )?;
        let mut map: std::collections::HashMap<String, Vec<Review>> =
            std::collections::HashMap::new();
        let rows = stmt.query_map([], |row| {
            Ok(Review {
                node_id:     row.get(0)?,
                reviewed_at: row.get(1)?,
                question:    row.get(2)?,
                answer:      row.get(3)?,
                feedback:    row.get(4)?,
                score:       row.get(5)?,
            })
        })?;
        for r in rows {
            let rev = r?;
            map.entry(rev.node_id.clone()).or_default().push(rev);
        }
        Ok(map)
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
