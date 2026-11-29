//! What Claude Code says about the person's account, plan, models and usage windows, read
//! into views that never hold an e-mail address or an organisation.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::adapters::codex::UsageWindow;

/// What Mosspit found of Claude Code.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ClaudeStatus {
    pub found: bool,
    /// Claude Code's version, once it has started.
    pub version: Option<String>,
    pub signed_in: bool,
    /// The plan in words, such as "Claude Pro".
    pub plan: Option<String>,
    pub models: Vec<ClaudeModel>,
    /// The usage windows Claude Code reported, the shortest first.
    pub usage: Vec<UsageWindow>,
}

/// One model Claude Code offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ClaudeModel {
    /// The value Claude Code takes, such as "haiku" or "default".
    pub id: String,
    pub name: String,
    /// The efforts it supports, in Claude Code's order.
    pub efforts: Vec<String>,
}

/// The account part of an `initialize` answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountFacts {
    pub signed_in: bool,
    pub plan: Option<String>,
    /// Whether usage is covered by a Claude plan rather than charged per token.
    pub subscription: bool,
    /// The plan as a word from the fixed list the log may name.
    pub plan_word: Option<&'static str>,
}

/// Reads the account without keeping its e-mail address or organisation.
pub fn read_account(answer: &Value) -> AccountFacts {
    let Some(account) = answer.get("account").filter(|account| account.is_object()) else {
        return AccountFacts::default();
    };
    let subscription = account
        .get("subscriptionType")
        .and_then(Value::as_str)
        .filter(|kind| !kind.trim().is_empty());
    let provider = account
        .get("apiProvider")
        .and_then(Value::as_str)
        .filter(|kind| !kind.trim().is_empty());
    AccountFacts {
        signed_in: subscription.is_some() || provider.is_some(),
        plan: subscription.map(plan_words),
        subscription: subscription.is_some(),
        plan_word: subscription.map(plan_word),
    }
}

/// A subscription type from the fixed list the log may name.
pub fn plan_word(kind: &str) -> &'static str {
    match tier(kind).as_str() {
        "free" => "free",
        "pro" => "pro",
        "max" => "max",
        "ultra" => "ultra",
        "team" => "team",
        "enterprise" => "enterprise",
        _ => "other",
    }
}

/// The plan's own word, in lower case. Claude Code names a plan either by that word alone
/// or in full, such as "Claude Max".
fn tier(kind: &str) -> String {
    let kind = kind.trim().to_lowercase();
    kind.strip_prefix("claude ")
        .map(str::trim)
        .unwrap_or(&kind)
        .to_owned()
}

/// A subscription type as the person knows it.
pub fn plan_words(kind: &str) -> String {
    let name = match tier(kind).as_str() {
        "free" => "Free",
        "pro" => "Pro",
        "max" => "Max",
        "ultra" => "Ultra",
        "team" => "Team",
        "enterprise" => "Enterprise",
        _ => return "Claude".to_owned(),
    };
    format!("Claude {name}")
}

/// The models an `initialize` answer lists.
pub fn read_models(answer: &Value) -> Vec<ClaudeModel> {
    let Some(models) = answer.get("models").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|model| {
            let id = model.get("value").and_then(Value::as_str)?.to_owned();
            let name = model
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&id)
                .to_owned();
            let supports = model.get("supportsEffort").and_then(Value::as_bool) != Some(false);
            let efforts = model
                .get("supportedEffortLevels")
                .and_then(Value::as_array)
                .filter(|_| supports)
                .map(|levels| {
                    levels
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            Some(ClaudeModel { id, name, efforts })
        })
        .collect()
}

/// Claude Code's version from an `initialize` answer.
pub fn version_of(answer: &Value) -> Option<String> {
    let version = answer.get("claude_code_version").and_then(Value::as_str)?;
    crate::log::Version::parse(version).map(|version| version.as_str().to_owned())
}

/// The usage windows Mosspit keeps, by Claude Code's name for each. A window an event leaves
/// out keeps its last value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    windows: BTreeMap<String, Window>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    utilization: f64,
    resets_at: Option<i64>,
}

impl Limits {
    /// Takes in a `rate_limit_event`.
    pub fn merge(&mut self, event: &Value) {
        let Some(info) = event.get("rate_limit_info") else {
            return;
        };
        if let Some(windows) = info.get("unifiedWindows").and_then(Value::as_object) {
            for (name, window) in windows {
                if let Some(utilization) = window.get("utilization").and_then(Value::as_f64) {
                    self.windows.insert(
                        name.clone(),
                        Window {
                            utilization,
                            resets_at: window.get("resetsAt").and_then(Value::as_i64),
                        },
                    );
                }
            }
        } else if let (Some(name), Some(utilization)) = (
            info.get("rateLimitType").and_then(Value::as_str),
            info.get("utilization").and_then(Value::as_f64),
        ) {
            self.windows.insert(
                name.to_owned(),
                Window {
                    utilization,
                    resets_at: info.get("resetsAt").and_then(Value::as_i64),
                },
            );
        }
    }

    /// The windows in words, the shortest first.
    pub fn windows(&self) -> Vec<UsageWindow> {
        let mut windows: Vec<(&String, &Window)> = self.windows.iter().collect();
        windows.sort_by_key(|(name, _)| window_order(name));
        windows
            .into_iter()
            .map(|(name, window)| UsageWindow {
                label: window_label(name),
                used_percent: (window.utilization * 100.0).clamp(0.0, 100.0).round() as u32,
                resets_at_ms: window.resets_at.map(|seconds| seconds.saturating_mul(1000)),
            })
            .collect()
    }
}

fn window_order(name: &str) -> u8 {
    match name {
        "five_hour" => 0,
        "seven_day" => 1,
        name if name.starts_with("seven_day") => 2,
        _ => 3,
    }
}

/// A window's name in words: "5-hour limit", "weekly limit".
pub fn window_label(name: &str) -> String {
    match name {
        "five_hour" => "5-hour limit".to_owned(),
        "seven_day" => "weekly limit".to_owned(),
        "seven_day_opus" => "weekly Opus limit".to_owned(),
        "seven_day_sonnet" => "weekly Sonnet limit".to_owned(),
        _ => "usage limit".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_account_reads_without_its_email_or_organisation() {
        let answer = json!({ "account": {
            "email": "person@example.com", "organization": "Example",
            "subscriptionType": "max", "apiProvider": "firstParty" } });
        let facts = read_account(&answer);
        assert_eq!(
            facts,
            AccountFacts {
                signed_in: true,
                plan: Some("Claude Max".into()),
                subscription: true,
                plan_word: Some("max"),
            }
        );
        assert!(!format!("{facts:?}").contains("example"));
    }

    #[test]
    fn a_missing_account_is_signed_out() {
        assert_eq!(read_account(&json!({})), AccountFacts::default());
        assert_eq!(
            read_account(&json!({ "account": null })),
            AccountFacts::default()
        );
        assert_eq!(
            read_account(&json!({ "account": {} })),
            AccountFacts::default()
        );
    }

    #[test]
    fn an_account_without_a_plan_pays_per_token() {
        let facts = read_account(&json!({ "account": { "apiProvider": "firstParty" } }));
        assert!(facts.signed_in);
        assert!(!facts.subscription);
        assert_eq!(facts.plan, None);
    }

    #[test]
    fn plans_read_as_words() {
        assert_eq!(plan_words("pro"), "Claude Pro");
        assert_eq!(plan_words("enterprise"), "Claude Enterprise");
        assert_eq!(plan_words("something_new"), "Claude");
        assert_eq!(plan_words("Claude Max"), "Claude Max");
        assert_eq!(plan_words(" claude ultra "), "Claude Ultra");
        assert_eq!(plan_words("Claude person@example.com"), "Claude");
        assert_eq!(plan_word("Claude Pro"), "pro");
        assert_eq!(plan_word("max"), "max");
        assert_eq!(plan_word("person@example.com"), "other");
    }

    #[test]
    fn windows_merge_and_come_shortest_first() {
        let mut limits = Limits::default();
        limits.merge(&json!({ "rate_limit_info": { "unifiedWindows": {
            "seven_day": { "utilization": 0.12, "resetsAt": 1_796_292_000 } } } }));
        limits.merge(&json!({ "rate_limit_info": { "unifiedWindows": {
            "five_hour": { "utilization": 0.456, "resetsAt": null } } } }));
        assert_eq!(
            limits.windows(),
            vec![
                UsageWindow {
                    label: "5-hour limit".into(),
                    used_percent: 46,
                    resets_at_ms: None,
                },
                UsageWindow {
                    label: "weekly limit".into(),
                    used_percent: 12,
                    resets_at_ms: Some(1_796_292_000_000),
                },
            ]
        );
    }
}
