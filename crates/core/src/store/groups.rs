//! Named groups of bots, kept in the person's order.

use rusqlite::{TransactionBehavior, params};

use super::{Store, StoreError, missing_parent};
use crate::ids::{BotId, GroupId};

/// A group of bots in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupRecord {
    pub id: GroupId,
    pub name: String,
    pub created_at_ms: i64,
}

impl Store {
    /// Every group, in the person's order.
    pub fn groups(&self) -> Result<Vec<GroupRecord>, StoreError> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, name, created_at_ms FROM groups ORDER BY position, created_at_ms, id",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(GroupRecord {
                id: GroupId::new(row.get::<_, String>(0)?),
                name: row.get(1)?,
                created_at_ms: row.get(2)?,
            });
        }
        Ok(out)
    }

    /// Saves a new group after the last one.
    pub fn create_group(&self, group: &GroupRecord) -> Result<(), StoreError> {
        self.conn().execute(
            "INSERT INTO groups (id, name, position, created_at_ms)
             VALUES (?1, ?2, (SELECT COALESCE(MAX(position), -1) + 1 FROM groups), ?3)",
            params![group.id.as_str(), group.name, group.created_at_ms],
        )?;
        Ok(())
    }

    pub fn rename_group(&self, id: &GroupId, name: &str) -> Result<(), StoreError> {
        let changed = self.conn().execute(
            "UPDATE groups SET name = ?2 WHERE id = ?1",
            params![id.as_str(), name],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("group {id}")));
        }
        Ok(())
    }

    /// Deletes a group. Its bots stay, in no group.
    pub fn delete_group(&self, id: &GroupId) -> Result<(), StoreError> {
        // Its bots are taken out through ON DELETE SET NULL.
        let changed = self
            .conn()
            .execute("DELETE FROM groups WHERE id = ?1", params![id.as_str()])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("group {id}")));
        }
        Ok(())
    }

    /// Puts the groups in the given order. A group left out follows them in its old order.
    /// Ids of no group are passed over.
    pub fn order_groups(&self, ids: &[GroupId]) -> Result<(), StoreError> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT id FROM groups ORDER BY position, created_at_ms, id")?;
            stmt.query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let mut order: Vec<&str> = Vec::with_capacity(old.len());
        for id in ids {
            if old.iter().any(|known| known == id.as_str()) && !order.contains(&id.as_str()) {
                order.push(id.as_str());
            }
        }
        for id in &old {
            if !order.contains(&id.as_str()) {
                order.push(id);
            }
        }
        for (position, id) in order.iter().enumerate() {
            tx.execute(
                "UPDATE groups SET position = ?2 WHERE id = ?1",
                params![id, i64::try_from(position)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Puts a bot in a group, or in none.
    pub fn set_bot_group(&self, bot: &BotId, group: Option<&GroupId>) -> Result<(), StoreError> {
        let changed = self
            .conn()
            .execute(
                "UPDATE bots SET in_group = ?2 WHERE id = ?1",
                params![bot.as_str(), group.map(GroupId::as_str)],
            )
            .map_err(|e| {
                let group = group.map(ToString::to_string).unwrap_or_default();
                missing_parent(e, format!("group {group}"))
            })?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("bot {bot}")));
        }
        Ok(())
    }
}
