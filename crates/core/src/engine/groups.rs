//! Groups: named sections of the bot list that the person keeps in their own order.

use super::*;
use crate::ids::GroupId;
use crate::store::GroupRecord;
use crate::view::GroupView;

/// The longest a group's name may be, in characters.
const GROUP_NAME_LENGTH: usize = 40;

impl Engine {
    pub fn groups(&self) -> Result<Vec<GroupView>, EngineError> {
        Ok(self
            .inner
            .store
            .groups()?
            .into_iter()
            .map(group_view)
            .collect())
    }

    pub fn new_group(&self, name: &str) -> Result<GroupView, EngineError> {
        let name = self.checked_group_name(name, None)?;
        let group = GroupRecord {
            id: GroupId::new(self.fresh_id("group")),
            name,
            created_at_ms: self.now(),
        };
        self.inner.store.create_group(&group)?;
        self.emit_groups();
        Ok(group_view(group))
    }

    pub fn rename_group(&self, id: &GroupId, name: &str) -> Result<GroupView, EngineError> {
        self.group_record(id)?;
        let name = self.checked_group_name(name, Some(id))?;
        self.inner.store.rename_group(id, &name)?;
        self.emit_groups();
        Ok(GroupView {
            id: id.clone(),
            name,
        })
    }

    /// Deletes a group. Its bots stay, in no group.
    pub fn delete_group(&self, id: &GroupId) -> Result<(), EngineError> {
        self.group_record(id)?;
        self.inner.store.delete_group(id)?;
        // The rows go first, so none names a group the UI no longer has.
        self.emit_bots();
        self.emit_groups();
        Ok(())
    }

    /// Puts the groups in the given order. A group left out follows them in its old order.
    pub fn order_groups(&self, ids: &[GroupId]) -> Result<Vec<GroupView>, EngineError> {
        self.inner.store.order_groups(ids)?;
        let groups = self.groups()?;
        self.inner.sink.send(ViewUpdate::Groups {
            groups: groups.clone(),
        });
        Ok(groups)
    }

    /// Puts a bot in a group, or in none. It may move while it works.
    pub fn set_bot_group(
        &self,
        bot: &BotId,
        group: Option<&GroupId>,
    ) -> Result<BotView, EngineError> {
        self.bot_record(bot)?;
        if let Some(group) = group {
            self.group_record(group)?;
        }
        self.inner.store.set_bot_group(bot, group)?;
        self.emit_bots();
        self.bot_view_of(bot)
    }

    pub(super) fn group_record(&self, id: &GroupId) -> Result<GroupRecord, EngineError> {
        self.inner
            .store
            .groups()?
            .into_iter()
            .find(|group| &group.id == id)
            .ok_or_else(|| not_found("group", id))
    }

    /// A group's name, trimmed, once it is known to be short enough and unlike any other
    /// group's. `own` is the group being renamed, which may keep its name in another case.
    fn checked_group_name(&self, name: &str, own: Option<&GroupId>) -> Result<String, EngineError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(EngineError::Invalid("Give the group a name.".into()));
        }
        if name.chars().count() > GROUP_NAME_LENGTH {
            return Err(EngineError::Invalid(
                "Keep the group's name to 40 characters or fewer.".into(),
            ));
        }
        let lower = name.to_lowercase();
        if let Some(other) = self
            .inner
            .store
            .groups()?
            .into_iter()
            .find(|group| Some(&group.id) != own && group.name.to_lowercase() == lower)
        {
            return Err(EngineError::Invalid(format!(
                "There is already a group called \"{}\".",
                other.name
            )));
        }
        Ok(name.to_owned())
    }

    fn emit_groups(&self) {
        if let Ok(groups) = self.groups() {
            self.inner.sink.send(ViewUpdate::Groups { groups });
        }
    }
}

fn group_view(group: GroupRecord) -> GroupView {
    GroupView {
        id: group.id,
        name: group.name,
    }
}
