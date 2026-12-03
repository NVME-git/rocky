use anyhow::Result;
use rusqlite::params;

use super::Db;

use super::Lesson;

impl Db {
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

}
