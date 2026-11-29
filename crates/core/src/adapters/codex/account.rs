//! What Codex says about the person's ChatGPT account, its usage limits and its models, read
//! into views that never hold an e-mail address or an account id.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// What Mosspit found of Codex.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexStatus {
    pub found: bool,
    /// Codex's version, once its app server has started.
    pub version: Option<String>,
    pub signed_in: bool,
    /// The plan in words, such as "ChatGPT Plus".
    pub plan: Option<String>,
    /// True while a sign-in waits on the browser.
    pub signing_in: bool,
    /// The usage windows the server reported, the shortest first.
    pub usage: Vec<UsageWindow>,
}

/// How much of one usage window is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UsageWindow {
    /// The window in words, such as "5-hour limit".
    pub label: String,
    pub used_percent: u32,
    /// When the window starts again, in Unix milliseconds.
    pub resets_at_ms: Option<i64>,
}

/// One model the subscription offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CodexModel {
    pub id: String,
    pub name: String,
    /// The thinking efforts it supports, in the server's order.
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub images: bool,
}

/// The account part of an `account/read` answer: signed in with ChatGPT, and the plan in words.
pub fn read_account(answer: &Value) -> (bool, Option<String>) {
    let account = answer.get("account").filter(|account| !account.is_null());
    match account {
        Some(account) if account.get("type").and_then(Value::as_str) == Some("chatgpt") => {
            let plan = account
                .get("planType")
                .and_then(Value::as_str)
                .map(plan_words);
            (true, plan)
        }
        _ => (false, None),
    }
}

/// A plan type as the person knows it.
pub fn plan_words(plan: &str) -> String {
    let name = match plan {
        "free" => "Free",
        "go" => "Go",
        "plus" => "Plus",
        "pro" => "Pro",
        "prolite" => "Pro Lite",
        "team" => "Team",
        "business" => "Business",
        "enterprise" => "Enterprise",
        "edu" => "Edu",
        _ => return "ChatGPT".to_owned(),
    };
    format!("ChatGPT {name}")
}

/// A plan type from the fixed list the log may name.
pub fn plan_word(plan: &str) -> &'static str {
    match plan {
        "free" => "free",
        "go" => "go",
        "plus" => "plus",
        "pro" => "pro",
        "prolite" => "prolite",
        "team" => "team",
        "business" => "business",
        "enterprise" => "enterprise",
        "edu" => "edu",
        _ => "other",
    }
}

/// The two usage windows Mosspit keeps, merged as the server asks: a window a rolling update
/// leaves out keeps its last value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    primary: Option<Window>,
    secondary: Option<Window>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    used_percent: u32,
    minutes: Option<i64>,
    resets_at: Option<i64>,
}

impl Limits {
    /// Takes in a rate limit snapshot, from a read or an update.
    pub fn merge(&mut self, snapshot: &Value) {
        if let Some(window) = window(snapshot.get("primary")) {
            self.primary = Some(window);
        }
        if let Some(window) = window(snapshot.get("secondary")) {
            self.secondary = Some(window);
        }
    }

    /// The windows in words, the shortest first.
    pub fn windows(&self) -> Vec<UsageWindow> {
        let mut windows: Vec<Window> = [self.primary, self.secondary]
            .into_iter()
            .flatten()
            .collect();
        windows.sort_by_key(|window| window.minutes.unwrap_or(i64::MAX));
        windows
            .into_iter()
            .map(|window| UsageWindow {
                label: window_label(window.minutes),
                used_percent: window.used_percent,
                resets_at_ms: window.resets_at.map(|seconds| seconds.saturating_mul(1000)),
            })
            .collect()
    }
}

fn window(value: Option<&Value>) -> Option<Window> {
    let value = value.filter(|value| value.is_object())?;
    let used = value.get("usedPercent").and_then(Value::as_f64)?;
    Some(Window {
        used_percent: used.clamp(0.0, 100.0).round() as u32,
        minutes: value.get("windowDurationMins").and_then(Value::as_i64),
        resets_at: value.get("resetsAt").and_then(Value::as_i64),
    })
}

/// A window's length in words: "5-hour limit", "weekly limit".
pub fn window_label(minutes: Option<i64>) -> String {
    const HOUR: i64 = 60;
    const DAY: i64 = 24 * HOUR;
    const WEEK: i64 = 7 * DAY;
    let Some(minutes) = minutes.filter(|minutes| *minutes > 0) else {
        return "usage limit".to_owned();
    };
    let length = match minutes {
        WEEK => "weekly".to_owned(),
        DAY => "daily".to_owned(),
        m if m % WEEK == 0 => format!("{}-week", m / WEEK),
        m if m % DAY == 0 => format!("{}-day", m / DAY),
        m if m % HOUR == 0 => format!("{}-hour", m / HOUR),
        m => format!("{m}-minute"),
    };
    format!("{length} limit")
}

/// The models a `model/list` page offers, without the hidden ones.
pub fn read_models(page: &Value) -> Vec<(bool, CodexModel)> {
    let Some(models) = page.get("data").and_then(Value::as_array) else {
        return Vec::new();
    };
    models
        .iter()
        .filter(|model| model.get("hidden").and_then(Value::as_bool) != Some(true))
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str)?.to_owned();
            let name = model
                .get("displayName")
                .and_then(Value::as_str)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or(&id)
                .to_owned();
            let efforts = model
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
                .map(|efforts| {
                    efforts
                        .iter()
                        .filter_map(|effort| effort.get("reasoningEffort").and_then(Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let default_effort = model
                .get("defaultReasoningEffort")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let images = model
                .get("inputModalities")
                .and_then(Value::as_array)
                .is_none_or(|kinds| kinds.iter().any(|kind| kind.as_str() == Some("image")));
            let default = model.get("isDefault").and_then(Value::as_bool) == Some(true);
            Some((
                default,
                CodexModel {
                    id,
                    name,
                    efforts,
                    default_effort,
                    images,
                },
            ))
        })
        .collect()
}

/// Codex's version from the user agent its `initialize` answer carries, such as
/// "mosspit/0.167.0 (Linux 1.0; x86_64)".
pub fn version_of(user_agent: &str) -> Option<String> {
    let rest = user_agent.split_once('/')?.1;
    let version = rest.split_whitespace().next()?;
    crate::log::Version::parse(version).map(|version| version.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn window_lengths_read_as_words() {
        assert_eq!(window_label(Some(300)), "5-hour limit");
        assert_eq!(window_label(Some(10_080)), "weekly limit");
        assert_eq!(window_label(Some(1_440)), "daily limit");
        assert_eq!(window_label(Some(43_200)), "30-day limit");
        assert_eq!(window_label(Some(20_160)), "2-week limit");
        assert_eq!(window_label(Some(90)), "90-minute limit");
        assert_eq!(window_label(None), "usage limit");
    }

    #[test]
    fn plans_read_as_words() {
        assert_eq!(plan_words("plus"), "ChatGPT Plus");
        assert_eq!(plan_words("pro"), "ChatGPT Pro");
        assert_eq!(plan_words("self_serve_business_usage_based"), "ChatGPT");
        assert_eq!(plan_word("ent26"), "other");
    }

    #[test]
    fn an_update_keeps_a_window_it_leaves_out() {
        let mut limits = Limits::default();
        limits.merge(&json!({
            "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1_795_957_792 },
            "secondary": { "usedPercent": 3, "windowDurationMins": 10_080, "resetsAt": null },
        }));
        limits.merge(&json!({ "primary": { "usedPercent": 14, "windowDurationMins": 300 }, "secondary": null }));
        assert_eq!(
            limits.windows(),
            vec![
                UsageWindow {
                    label: "5-hour limit".into(),
                    used_percent: 14,
                    resets_at_ms: None
                },
                UsageWindow {
                    label: "weekly limit".into(),
                    used_percent: 3,
                    resets_at_ms: None
                },
            ]
        );
    }

    #[test]
    fn a_window_the_server_never_sent_is_not_shown() {
        let mut limits = Limits::default();
        limits.merge(&json!({ "primary": null, "secondary": { "usedPercent": 91, "windowDurationMins": 10_080 } }));
        let windows = limits.windows();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].label, "weekly limit");
        assert_eq!(windows[0].used_percent, 91);
    }

    #[test]
    fn the_version_comes_from_the_user_agent() {
        let agent = "mosspit/0.167.0 (Linux 1.0; x86_64) xterm (mosspit; 0.1.0)";
        assert_eq!(version_of(agent), Some("0.167.0".into()));
        assert_eq!(version_of("no version here"), None);
        assert_eq!(version_of("x/not-a-version (y)"), None);
    }

    #[test]
    fn an_account_without_chatgpt_is_signed_out() {
        assert_eq!(read_account(&json!({ "account": null })), (false, None));
        assert_eq!(
            read_account(&json!({ "account": { "type": "apiKey" } })),
            (false, None)
        );
        let signed_in = json!({ "account": { "type": "chatgpt", "email": "a@example.com", "planType": "plus" } });
        assert_eq!(
            read_account(&signed_in),
            (true, Some("ChatGPT Plus".into()))
        );
    }
}
