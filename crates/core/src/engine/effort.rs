//! A bot's thinking effort: setting it alone, checked against what its model, agent or
//! server offers, and what a turn on an OpenAI-compatible server is sent.

use super::*;
use crate::adapters::acp;
use crate::backend::ReasoningEffort;

/// The category an agent gives the option that sets how hard it thinks.
const THOUGHT_LEVEL: &str = "thought_level";
const HERMES: &str = "Hermes chooses its own thinking effort.";
const NOT_OFFERED: &str = "That thinking effort isn't one this model offers. Choose another.";
const NONE_OFFERED: &str = "This model has no thinking effort to choose.";

/// Whether the bot record keeps the thinking effort itself on this kind of backend. An agent
/// keeps it among its options, and Hermes has none.
pub(super) fn keeps_effort(kind: BackendKind) -> bool {
    matches!(
        kind,
        BackendKind::Codex | BackendKind::ClaudeCode | BackendKind::OpenAi
    )
}

/// Where a checked effort is kept.
enum Place {
    /// The bot's own effort.
    Own,
    /// The agent option with this id.
    Option(String),
}

impl Engine {
    /// Sets a bot's thinking effort, empty for its model's or agent's default. Only a level
    /// the bot's model, agent or server offers is taken. It applies from the next turn, so a
    /// turn already running is left alone, and nothing is written in the conversation.
    pub async fn set_effort(&self, id: &BotId, effort: &str) -> Result<BotView, EngineError> {
        let effort = effort.trim();
        let bot = self.bot_record(id)?;
        let backend = self.backend_record(&bot.backend)?;
        let place = match backend.kind {
            BackendKind::Hermes => return Err(EngineError::Invalid(HERMES.into())),
            BackendKind::OpenAi => {
                if !effort.is_empty() && ReasoningEffort::parse(effort).is_none() {
                    return Err(EngineError::Invalid(NOT_OFFERED.into()));
                }
                Place::Own
            }
            BackendKind::Codex => {
                let models = self.codex_models(&backend.id).await?;
                let model = match &bot.model {
                    Some(wanted) => models.iter().find(|known| &known.id == wanted),
                    None => models.first(),
                };
                check_offered(model.map(|known| known.efforts.as_slice()), effort)?;
                Place::Own
            }
            BackendKind::ClaudeCode => {
                let models = self.claude_models(&backend.id).await?;
                let wanted = bot.model.as_deref().unwrap_or("default");
                let model = models.iter().find(|known| known.id == wanted);
                check_offered(model.map(|known| known.efforts.as_slice()), effort)?;
                Place::Own
            }
            BackendKind::Acp => {
                let name = acp::agent(&backend.agent)
                    .map_or_else(|| backend.label.clone(), |named| named.name.to_owned());
                let option = self
                    .acp_options(&backend.id)
                    .await?
                    .into_iter()
                    .find(|option| option.category.as_deref() == Some(THOUGHT_LEVEL))
                    .ok_or_else(|| {
                        EngineError::Invalid(format!("{name} has no thinking effort to choose."))
                    })?;
                let known = effort.is_empty() || option.choices.iter().any(|c| c.value == effort);
                if !known {
                    return Err(EngineError::Invalid(format!(
                        "That thinking effort isn't one {name} offers. Choose another."
                    )));
                }
                Place::Option(option.id)
            }
        };

        // The level was checked for where the bot ran then, so it is kept only if it still does.
        let switching = lock(&self.inner.switching);
        let mut now = self.bot_record(id)?;
        if now.backend != bot.backend || now.model != bot.model {
            return Err(EngineError::Invalid(format!(
                "{}'s backend or model changed meanwhile. Choose its thinking effort again.",
                now.name
            )));
        }
        match place {
            Place::Own => now.effort = effort.to_owned(),
            Place::Option(option) if effort.is_empty() => {
                now.options.remove(&option);
            }
            Place::Option(option) => {
                now.options.insert(option, effort.to_owned());
            }
        }
        self.inner.store.save_bot(&now)?;
        drop(switching);
        self.emit_bots();
        self.bot_view_of(id)
    }

    /// The thinking effort a turn on an OpenAI-compatible server is sent: its bot's, or none
    /// for the server's default and on every other backend.
    pub(super) fn chat_effort(
        &self,
        record: &SessionRecord,
    ) -> Result<Option<ReasoningEffort>, EngineError> {
        let Some(bot) = &record.bot else {
            return Ok(None);
        };
        if self.backend_record(&record.backend)?.kind != BackendKind::OpenAi {
            return Ok(None);
        }
        let bot = self.bot_record(bot)?;
        match bot.effort.as_str() {
            "" => Ok(None),
            word => ReasoningEffort::parse(word)
                .map(Some)
                .ok_or_else(|| EngineError::Invalid(NOT_OFFERED.into())),
        }
    }
}

/// Refuses an effort the model doesn't list, or any effort for a model that lists none. The
/// model's own default is always taken.
fn check_offered(efforts: Option<&[String]>, effort: &str) -> Result<(), EngineError> {
    let efforts = efforts.unwrap_or_default();
    if effort.is_empty() || efforts.iter().any(|known| known == effort) {
        Ok(())
    } else if efforts.is_empty() {
        Err(EngineError::Invalid(NONE_OFFERED.into()))
    } else {
        Err(EngineError::Invalid(NOT_OFFERED.into()))
    }
}
