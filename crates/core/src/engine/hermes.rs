//! The Hermes sections of the rail: the conversations a Hermes server holds from elsewhere,
//! plain conversations with its agents, and the Hermes bots added to its list.

use std::collections::HashSet;

use super::*;
use crate::adapters::hermes::{SESSION_PAGE, Skill, Toolset};
use crate::view::{
    AbilitiesView, HermesAgentView, HermesConversationView, HermesSectionView,
    RemoteConversationView, SkillView, ToolsetView,
};

/// The source the server gives sessions made through its API, which Mosspit's own are.
const API_SOURCE: &str = "api_server";
/// How many pages of sessions a listing reads at most.
const MAX_PAGES: u32 = 10;
const UNTITLED: &str = "Untitled conversation";

impl Engine {
    /// Every Hermes server's section, with Mosspit's own conversations in each.
    pub fn hermes_sections(&self) -> Result<Vec<HermesSectionView>, EngineError> {
        let store = &self.inner.store;
        let sessions: Vec<SessionRecord> = store
            .sessions()?
            .into_iter()
            .filter(|record| record.section)
            .collect();
        let mut servers = Vec::new();
        for backend in store.backends()? {
            if backend.kind != BackendKind::Hermes {
                continue;
            }
            let handles = std::iter::once(String::new()).chain(store.hermes_bots(&backend.id)?);
            servers.push((backend, handles.collect::<Vec<_>>()));
        }
        let live = lock(&self.inner.live);
        Ok(servers
            .into_iter()
            .map(|(backend, handles)| {
                let agents = handles
                    .into_iter()
                    .map(|handle| {
                        let name = agent_name_of(&backend.label, &handle);
                        let conversations = sessions
                            .iter()
                            .filter(|r| r.backend == backend.id && r.handle == handle)
                            .map(|r| section_view(r, &name, &backend.label, live.get(&r.id)))
                            .collect();
                        HermesAgentView {
                            look: name.clone(),
                            name,
                            handle,
                            conversations,
                        }
                    })
                    .collect();
                HermesSectionView {
                    backend: backend.id,
                    label: backend.label,
                    agents,
                }
            })
            .collect())
    }

    /// The conversations a Hermes agent holds from elsewhere, the most recently active first.
    /// Mosspit's own, and those of the person's bots, are left out.
    pub async fn hermes_list(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<Vec<RemoteConversationView>, EngineError> {
        let hermes = self.hermes_agent(backend, handle).await?;
        let mut all = Vec::new();
        let mut offset = 0;
        for _ in 0..MAX_PAGES {
            let page = hermes
                .list_sessions(offset, SESSION_PAGE)
                .await
                .map_err(|error| agent_error(handle, error))?;
            offset += u32::try_from(page.sessions.len()).unwrap_or(SESSION_PAGE);
            let done = !page.has_more || page.sessions.is_empty();
            all.extend(page.sessions);
            if done {
                break;
            }
        }
        let own: HashSet<String> = self
            .section_records(backend, Some(handle))?
            .into_iter()
            .filter_map(|record| record.remote_id)
            .collect();
        let shown = all
            .iter()
            .filter(|session| session.source != API_SOURCE && !own.contains(&session.id))
            .map(remote_view)
            .collect();
        lock(&self.inner.listings).insert((backend.clone(), handle.to_owned()), all);
        Ok(shown)
    }

    /// What an agent can use, read from its server. The two lists are read together, and one
    /// that can't be read carries the sentence to show instead. A chat backend has neither.
    pub async fn abilities(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<AbilitiesView, EngineError> {
        if self.backend_record(backend)?.kind != BackendKind::Hermes {
            return Ok(AbilitiesView {
                hermes: false,
                toolsets: Vec::new(),
                toolsets_error: None,
                skills: Vec::new(),
                skills_error: None,
            });
        }
        let hermes = self.hermes_agent(backend, handle).await?;
        let wait = self.inner.connect_timeout;
        let (toolsets, skills) = tokio::join!(
            tokio::time::timeout(wait, hermes.toolsets()),
            tokio::time::timeout(wait, hermes.skills()),
        );
        let (toolsets, toolsets_error) = read_or_say(toolsets, "tools", toolset_view);
        let (skills, skills_error) = read_or_say(skills, "skills", skill_view);
        Ok(AbilitiesView {
            hermes: true,
            toolsets,
            toolsets_error,
            skills,
            skills_error,
        })
    }

    /// A conversation held elsewhere, read from the server as it is now. Nothing is stored.
    pub async fn hermes_read(
        &self,
        backend: &BackendId,
        handle: &str,
        id: &str,
    ) -> Result<Vec<ThreadItem>, EngineError> {
        let hermes = self.hermes_agent(backend, handle).await?;
        let stored: Vec<StoredEvent> = hermes
            .transcript(id)
            .await
            .map_err(|error| agent_error(handle, error))?
            .into_iter()
            .zip(1..)
            .map(|(read, seq)| StoredEvent {
                seq,
                remote_seq: None,
                at_ms: read.at_ms,
                event: read.event,
            })
            .collect();
        Ok(project(&stored).items().to_vec())
    }

    /// Continues a conversation held elsewhere as a copy on the server that Mosspit owns. The
    /// copy's transcript becomes the first events of the new conversation. The original is
    /// left as it is.
    pub async fn hermes_continue(
        &self,
        backend: &BackendId,
        handle: &str,
        id: &str,
    ) -> Result<HermesConversationView, EngineError> {
        let hermes = self.hermes_agent(backend, handle).await?;
        let mut original = self.listed(backend, handle, id);
        if original.is_none() {
            self.hermes_list(backend, handle).await?;
            original = self.listed(backend, handle, id);
        }
        let copy = hermes
            .fork(id)
            .await
            .map_err(|error| agent_error(handle, error))?;
        let events = hermes
            .transcript(&copy.id)
            .await
            .map_err(|error| agent_error(handle, error))?;
        let title = original
            .as_ref()
            .and_then(|o| o.title.clone().or_else(|| o.preview.clone()))
            .or(copy.preview.clone())
            .map(|title| one_line(&title))
            .unwrap_or_default();
        let now = self.now();
        let mut record = self.section_record(backend, handle, now)?;
        record.remote_id = Some(copy.id);
        record.title = title;
        record.origin = original.map(|o| o.source).unwrap_or_default();
        let store = &self.inner.store;
        store.save_session(&record)?;
        let stored = events
            .iter()
            .try_for_each(|read| {
                store
                    .append_event(&record.id, None, &read.event, read.at_ms)
                    .map(drop)
            })
            .and_then(|()| {
                store
                    .append_event(&record.id, None, &BackendEvent::Continued, now)
                    .map(drop)
            });
        if let Err(error) = stored {
            let _ = store.delete_session(&record.id);
            return Err(error.into());
        }
        self.emit_hermes();
        self.section_view_of(&record.id)
    }

    /// Starts a plain conversation with a Hermes agent: no role, no instructions. An empty one
    /// already there is handed back instead of making another.
    pub fn hermes_new(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<HermesConversationView, EngineError> {
        let now = self.now();
        let record = self.section_record(backend, handle, now)?;
        for existing in self.section_records(backend, Some(handle))? {
            let fresh = existing.remote_id.is_none() && existing.origin.is_empty();
            if fresh && self.is_empty(&existing.id)? {
                return self.section_view_of(&existing.id);
            }
        }
        self.inner.store.save_session(&record)?;
        self.emit_hermes();
        self.section_view_of(&record.id)
    }

    /// Removes a conversation Mosspit started or continued from its section, while it is at
    /// rest. The server's copy is left alone, and its usage still counts in the spend.
    pub fn hermes_remove(&self, session: &SessionId) -> Result<(), EngineError> {
        let record = self.session_record(session)?;
        if !record.section {
            return Err(EngineError::Invalid(
                "That conversation isn't one of a Hermes section's.".into(),
            ));
        }
        let name = self.who(&record)?.name;
        self.ensure_at_rest(&name, session, " Stop it before removing it.")?;
        lock(&self.inner.live).remove(session);
        self.inner.store.delete_conversation(session)?;
        self.emit_hermes();
        self.emit_pending();
        self.emit_moment(Moment::BotDeleted {
            bot: BotId::new(session.as_str()),
        });
        Ok(())
    }

    /// Adds a Hermes bot to a server's list, or changes the key of one already there. The
    /// server is asked whether it has the handle, then for one thing that needs the key: the
    /// bot's own when one is given, the server's otherwise.
    pub async fn hermes_add_bot(
        &self,
        backend: &BackendId,
        handle: &str,
        key: Option<Secret>,
    ) -> Result<(), EngineError> {
        let handle = handle.trim();
        if handle.is_empty() {
            return Err(EngineError::Invalid(
                "Enter the Hermes bot's handle.".into(),
            ));
        }
        if handle.contains(['/', '?', '#', '%']) || handle.contains(char::is_whitespace) {
            return Err(EngineError::Invalid(
                "A handle is one word, such as researcher.".into(),
            ));
        }
        let record = self.backend_record(backend)?;
        if record.kind != BackendKind::Hermes {
            return Err(EngineError::Invalid(format!(
                "{} isn't a Hermes server.",
                record.label
            )));
        }
        if ["hermes", "default"].contains(&handle.to_lowercase().as_str()) {
            return Err(EngineError::Invalid(format!(
                "{handle} is Hermes on {} itself, which the section already shows.",
                record.label
            )));
        }
        let server_key = match record.key_ref.clone() {
            Some(name) => self.with_keys(move |keys| keys.get(&name)).await?,
            None => None,
        };
        let entered = key.is_some();
        let tried = key.clone().or(server_key);
        let (_, Some(hermes)) = build_agent(
            record.kind,
            &record.base_url,
            tried,
            handle,
            self.timeouts(),
        )?
        else {
            return Err(not_found("Hermes agent", &format!("{backend}/{handle}")));
        };
        if !hermes.has_agent().await? {
            return Err(EngineError::Invalid(format!(
                "Hermes on {} has no bot called {handle}.",
                record.label
            )));
        }
        match hermes.list_sessions(0, 1).await {
            Ok(_) => {}
            Err(BackendError::Unauthorized) if entered => {
                return Err(EngineError::Rejected(format!(
                    "{} didn't accept that key for {handle}.",
                    record.label
                )));
            }
            Err(BackendError::Unauthorized) => {
                return Err(EngineError::Rejected(format!(
                    "{handle} has its own key on {}. Enter it to add this bot.",
                    record.label
                )));
            }
            Err(error) => return Err(error.into()),
        }
        let name = hermes_key_name(backend, handle);
        let key_ref = match key {
            Some(key) => {
                let stored = name.clone();
                self.with_keys(move |keys| keys.set(&stored, &key)).await?;
                Some(name)
            }
            None => {
                self.forget_key(backend, handle).await?;
                None
            }
        };
        self.inner
            .store
            .add_hermes_bot(backend, handle, key_ref.as_deref(), self.now())?;
        self.forget_agent(backend, handle);
        self.emit_hermes();
        Ok(())
    }

    /// Takes a Hermes bot off a server's list, with Mosspit's conversations with it. The server
    /// is never told. Refused while one of the person's bots runs on it or one of those
    /// conversations is not at rest.
    pub async fn hermes_remove_bot(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<(), EngineError> {
        let users: Vec<String> = self
            .inner
            .store
            .bots()?
            .into_iter()
            .filter(|bot| &bot.backend == backend && bot.handle == handle)
            .map(|bot| bot.name)
            .collect();
        match users.as_slice() {
            [] => {}
            [one] => {
                return Err(EngineError::Invalid(format!(
                    "{one} runs on {handle}. Change what it runs on first."
                )));
            }
            many => {
                return Err(EngineError::Invalid(format!(
                    "{} run on {handle}. Change what they run on first.",
                    many.join(", ")
                )));
            }
        }
        let conversations = self.section_records(backend, Some(handle))?;
        for record in &conversations {
            self.ensure_at_rest(handle, &record.id, " Stop it before removing it.")?;
        }
        for record in &conversations {
            lock(&self.inner.live).remove(&record.id);
            self.inner.store.delete_conversation(&record.id)?;
            self.emit_moment(Moment::BotDeleted {
                bot: BotId::new(record.id.as_str()),
            });
        }
        self.forget_key(backend, handle).await?;
        self.inner.store.remove_hermes_bot(backend, handle)?;
        self.forget_agent(backend, handle);
        self.emit_hermes();
        self.emit_pending();
        Ok(())
    }

    /// Removes a server's section before the server goes: Mosspit's own conversations in it,
    /// stopping any turn that runs, and the Hermes bots on its list.
    pub(super) async fn remove_section(&self, backend: &BackendId) -> Result<(), EngineError> {
        let conversations = self.section_records(backend, None)?;
        for record in &conversations {
            self.drop_live(record).await;
            self.inner.store.delete_conversation(&record.id)?;
            self.emit_moment(Moment::BotDeleted {
                bot: BotId::new(record.id.as_str()),
            });
        }
        for handle in self.inner.store.hermes_bots(backend)? {
            self.forget_key(backend, &handle).await?;
            self.inner.store.remove_hermes_bot(backend, &handle)?;
        }
        if !conversations.is_empty() {
            self.emit_pending();
        }
        Ok(())
    }

    /// A handle a bot may run on: empty, or a Hermes bot on its server's list.
    pub(super) fn checked_handle(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<String, EngineError> {
        let record = self.backend_record(backend)?;
        let handle = handle.trim();
        if handle.is_empty() {
            return Ok(String::new());
        }
        if record.kind != BackendKind::Hermes {
            return Err(EngineError::Invalid(
                "Only a Hermes server hosts Hermes bots.".into(),
            ));
        }
        if !self
            .inner
            .store
            .hermes_bots(backend)?
            .iter()
            .any(|h| h == handle)
        {
            return Err(EngineError::Invalid(format!(
                "{} has no Hermes bot called {handle} on its list. Add it in the Hermes section first.",
                record.label
            )));
        }
        Ok(handle.to_owned())
    }

    /// Points a bot at another Hermes agent. Its current conversation lives with the old one,
    /// so it moves along while empty, and otherwise a new conversation takes its place.
    pub(super) fn move_to_agent(
        &self,
        bot: &mut BotRecord,
        handle: &str,
    ) -> Result<(), EngineError> {
        let _switching = lock(&self.inner.switching);
        bot.handle = handle.to_owned();
        if let Some(current) = bot.current.clone() {
            self.ensure_at_rest(&bot.name, &current, "")?;
            if self.is_empty(&current)? {
                let mut record = self.session_record(&current)?;
                record.handle = handle.to_owned();
                self.inner.store.save_session(&record)?;
                lock(&self.inner.live).remove(&current);
                return Ok(());
            }
        }
        let fresh = self.conversation_record(bot);
        self.inner.store.save_session(&fresh)?;
        self.inner.store.set_current(&bot.id, &fresh.id)?;
        bot.current = Some(fresh.id);
        Ok(())
    }

    /// The name an agent goes by: the server's label for its default agent, else its handle.
    pub(super) fn agent_name(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<String, EngineError> {
        Ok(agent_name_of(&self.backend_record(backend)?.label, handle))
    }

    pub(super) fn emit_hermes(&self) {
        if let Ok(sections) = self.hermes_sections() {
            self.inner.sink.send(ViewUpdate::Hermes { sections });
        }
    }

    /// The Hermes adapter for one agent of a server.
    async fn hermes_agent(
        &self,
        backend: &BackendId,
        handle: &str,
    ) -> Result<Arc<HermesBackend>, EngineError> {
        let record = self.backend_record(backend)?;
        if record.kind != BackendKind::Hermes {
            return Err(EngineError::Invalid(format!(
                "{} isn't a Hermes server.",
                record.label
            )));
        }
        self.agent(backend, handle).await?;
        lock(&self.inner.hermes)
            .get(&(backend.clone(), handle.to_owned()))
            .cloned()
            .ok_or_else(|| not_found("Hermes agent", &format!("{backend}/{handle}")))
    }

    /// Deletes a Hermes bot's own key from the key store, when it has one.
    async fn forget_key(&self, backend: &BackendId, handle: &str) -> Result<(), EngineError> {
        if let Some(name) = self.inner.store.hermes_bot_key(backend, handle)? {
            self.with_keys(move |keys| keys.delete(&name)).await?;
        }
        Ok(())
    }

    fn forget_agent(&self, backend: &BackendId, handle: &str) {
        let key = (backend.clone(), handle.to_owned());
        lock(&self.inner.backends).remove(&key);
        lock(&self.inner.hermes).remove(&key);
        lock(&self.inner.listings).remove(&key);
    }

    /// A session the agent's last listing had.
    fn listed(&self, backend: &BackendId, handle: &str, id: &str) -> Option<SessionSummary> {
        lock(&self.inner.listings)
            .get(&(backend.clone(), handle.to_owned()))?
            .iter()
            .find(|session| session.id == id)
            .cloned()
    }

    /// Mosspit's own conversations in a server's section, newest first, for one agent or all.
    fn section_records(
        &self,
        backend: &BackendId,
        handle: Option<&str>,
    ) -> Result<Vec<SessionRecord>, EngineError> {
        Ok(self
            .inner
            .store
            .sessions()?
            .into_iter()
            .filter(|r| r.section && &r.backend == backend)
            .filter(|r| handle.is_none_or(|handle| r.handle == handle))
            .collect())
    }

    /// A new, empty section conversation with an agent. It is not saved.
    fn section_record(
        &self,
        backend: &BackendId,
        handle: &str,
        now: i64,
    ) -> Result<SessionRecord, EngineError> {
        let record = self.backend_record(backend)?;
        if record.kind != BackendKind::Hermes {
            return Err(EngineError::Invalid(format!(
                "{} isn't a Hermes server.",
                record.label
            )));
        }
        if !handle.is_empty()
            && !self
                .inner
                .store
                .hermes_bots(backend)?
                .iter()
                .any(|h| h == handle)
        {
            return Err(EngineError::Invalid(format!(
                "{} has no Hermes bot called {handle} on its list.",
                record.label
            )));
        }
        Ok(SessionRecord {
            id: SessionId::new(self.fresh_id("h")),
            backend: backend.clone(),
            bot: None,
            remote_id: None,
            name: agent_name_of(&record.label, handle),
            title: String::new(),
            model: None,
            state: RunState::Idle,
            density: Density::Desk,
            created_at_ms: now,
            updated_at_ms: now,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            trial: false,
            handle: handle.to_owned(),
            section: true,
            origin: String::new(),
            schedule: String::new(),
        })
    }

    fn section_view_of(&self, session: &SessionId) -> Result<HermesConversationView, EngineError> {
        let record = self.session_record(session)?;
        let label = self.backend_record(&record.backend)?.label;
        let name = agent_name_of(&label, &record.handle);
        let live = lock(&self.inner.live);
        Ok(section_view(&record, &name, &label, live.get(session)))
    }
}

/// A title on one line, shortened as a conversation's title is.
fn one_line(text: &str) -> String {
    shorten(
        &text.split_whitespace().collect::<Vec<_>>().join(" "),
        TITLE_LENGTH,
    )
}

/// Where a Hermes bot's own key is kept in the key store.
fn hermes_key_name(backend: &BackendId, handle: &str) -> String {
    format!("hermes/{backend}/{handle}")
}

fn agent_name_of(label: &str, handle: &str) -> String {
    if handle.is_empty() { label } else { handle }.to_owned()
}

/// A section conversation's row, drawn like a bot's whose id is the conversation's own.
fn section_view(
    record: &SessionRecord,
    name: &str,
    label: &str,
    live: Option<&Live>,
) -> HermesConversationView {
    let bot = BotRecord {
        id: BotId::new(record.id.as_str()),
        backend: record.backend.clone(),
        name: name.to_owned(),
        model: None,
        density: record.density,
        role: String::new(),
        instructions: String::new(),
        look: String::new(),
        current: Some(record.id.clone()),
        created_at_ms: record.created_at_ms,
        handle: record.handle.clone(),
        folder: String::new(),
        access: String::new(),
        effort: String::new(),
        options: std::collections::BTreeMap::new(),
    };
    let view = live_view(live, BackendKind::Hermes);
    HermesConversationView {
        row: bot_view(bot, record, 1, label.to_owned(), view),
        remote_id: record.remote_id.clone(),
        continued_from: record.origin.clone(),
        created_at_ms: record.created_at_ms,
        updated_at_ms: record.updated_at_ms,
    }
}

/// A list read in time, or the sentence that says why it wasn't.
fn read_or_say<T, V>(
    read: Result<Result<Vec<T>, BackendError>, tokio::time::error::Elapsed>,
    what: &str,
    view: fn(T) -> V,
) -> (Vec<V>, Option<String>) {
    let error = match read {
        Ok(Ok(list)) => return (list.into_iter().map(view).collect(), None),
        Ok(Err(error)) => error,
        Err(_) => BackendError::TimedOut,
    };
    let sentence = match error {
        BackendError::Unreachable(_) | BackendError::Dropped => {
            format!("Couldn't reach Hermes to list its {what}.")
        }
        BackendError::TimedOut => {
            format!("Hermes didn't answer in time, so its {what} couldn't be listed.")
        }
        BackendError::Status { code: 404, .. } => {
            format!("This Hermes server is too old to list its {what}.")
        }
        BackendError::Unauthorized
        | BackendError::Status {
            code: 401 | 403, ..
        } => {
            format!("Hermes refused the key, so its {what} couldn't be listed.")
        }
        _ => format!(
            "Hermes couldn't list its {what}. That is a fault on the server, not in Mosspit."
        ),
    };
    (Vec::new(), Some(sentence))
}

fn toolset_view(toolset: Toolset) -> ToolsetView {
    ToolsetView {
        name: toolset.name,
        label: toolset.label,
        enabled: toolset.enabled,
        configured: toolset.configured,
        tools: toolset.tools,
    }
}

fn skill_view(skill: Skill) -> SkillView {
    SkillView {
        name: skill.name,
        description: skill.description,
        category: skill.category,
    }
}

fn remote_view(session: &SessionSummary) -> RemoteConversationView {
    let title = session
        .title
        .as_deref()
        .or(session.preview.as_deref())
        .map_or_else(|| UNTITLED.to_owned(), one_line);
    RemoteConversationView {
        id: session.id.clone(),
        source: session.source.clone(),
        title,
        message_count: u32::try_from(session.message_count).unwrap_or(u32::MAX),
        started_at_ms: session.started_at_ms,
        last_active_ms: session.last_active_ms,
    }
}
