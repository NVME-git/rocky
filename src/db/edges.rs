use anyhow::Result;
use chrono::Local;
use rusqlite::params;

use super::Db;

use super::{Edge, EdgeKind};

impl Db {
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
}
