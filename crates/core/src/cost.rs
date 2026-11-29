//! Works out what a turn cost from its token counts and a price table.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::event::Usage;

/// Millionths of a US dollar.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS,
)]
#[serde(transparent)]
#[ts(export)]
pub struct Micros(pub u64);

const MICROS_PER_DOLLAR: u64 = 1_000_000;
const DECIMAL_PLACES: usize = 6;

/// Text that isn't a dollar amount `Micros::parse_usd` accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("not a valid dollar amount")]
pub struct ParseUsdError;

impl Micros {
    /// Reads a dollar amount such as "3", "0.25" or "$15.00", to at most six decimal places.
    /// Signs, commas, exponents and amounts too large to hold are refused.
    pub fn parse_usd(text: &str) -> Result<Self, ParseUsdError> {
        let text = text.trim();
        let text = text.strip_prefix('$').unwrap_or(text);
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let has_point = text.contains('.');
        let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        if whole.is_empty()
            || !digits(whole)
            || !digits(fraction)
            || (has_point && fraction.is_empty())
            || fraction.len() > DECIMAL_PLACES
        {
            return Err(ParseUsdError);
        }
        let dollars = parse_digits(whole)?;
        let padded = format!("{fraction:0<DECIMAL_PLACES$}");
        let micros = parse_digits(&padded)?;
        dollars
            .checked_mul(MICROS_PER_DOLLAR)
            .and_then(|whole| whole.checked_add(micros))
            .map(Self)
            .ok_or(ParseUsdError)
    }
}

/// Reads ASCII digits into a number, refusing one that doesn't fit.
fn parse_digits(digits: &str) -> Result<u64, ParseUsdError> {
    digits.bytes().try_fold(0u64, |total, byte| {
        total
            .checked_mul(10)
            .and_then(|total| total.checked_add(u64::from(byte - b'0')))
            .ok_or(ParseUsdError)
    })
}

/// How a model is paid for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Billing {
    /// Charged per token.
    Metered,
    /// Covered by a plan with its own quota.
    Subscription,
    /// Runs on the user's own hardware.
    Local,
}

/// The price of one model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Price {
    /// Per million input tokens.
    pub input: Micros,
    /// Per million output tokens, reasoning included.
    pub output: Micros,
    /// Per million cached input tokens, when the provider discounts them.
    pub cached_input: Option<Micros>,
    pub billing: Billing,
    /// Where the price came from, such as "user" or a provider's price page.
    pub source: String,
}

/// What a turn cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum Cost {
    Known {
        micros: Micros,
        billing: Billing,
    },
    /// Counted against a plan, not charged per token.
    Subscription,
    /// No price is known, or the backend didn't report tokens.
    Unknown,
}

const TOKENS_PER_PRICE_UNIT: u128 = 1_000_000;
const MICROS_PER_CENT: u128 = 10_000;

/// Prices by model name. A name ending in `*` matches any model starting with the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PriceTable {
    prices: BTreeMap<String, Price>,
}

impl PriceTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, model: impl Into<String>, price: Price) {
        self.prices.insert(model.into(), price);
    }

    pub fn remove(&mut self, model: &str) -> Option<Price> {
        self.prices.remove(model)
    }

    /// An exact match wins. Otherwise the longest entry ending in `*` whose prefix matches.
    pub fn get(&self, model: &str) -> Option<&Price> {
        if let Some(price) = self.prices.get(model) {
            return Some(price);
        }
        self.prices
            .iter()
            .filter(|(key, _)| {
                key.strip_suffix('*')
                    .is_some_and(|prefix| model.starts_with(prefix))
            })
            .max_by_key(|(key, _)| key.len())
            .map(|(_, price)| price)
    }

    /// Entries sorted by model name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Price)> {
        self.prices
            .iter()
            .map(|(model, price)| (model.as_str(), price))
    }

    pub fn cost(&self, model: &str, usage: &Usage) -> Cost {
        let Some(price) = self.get(model) else {
            return Cost::Unknown;
        };
        if price.billing == Billing::Subscription {
            return Cost::Subscription;
        }
        let (Some(input), Some(output)) = (usage.input_tokens, usage.output_tokens) else {
            return Cost::Unknown;
        };
        let cached = usage.cached_input_tokens.unwrap_or(0).min(input);
        let uncached = input - cached;
        let cached_rate = price.cached_input.unwrap_or(price.input);

        // Output already includes reasoning tokens, so they are not added again.
        let total = u128::from(uncached)
            .saturating_mul(u128::from(price.input.0))
            .saturating_add(u128::from(cached).saturating_mul(u128::from(cached_rate.0)))
            .saturating_add(u128::from(output).saturating_mul(u128::from(price.output.0)));
        let micros = divide_rounding_half_up(total, TOKENS_PER_PRICE_UNIT);
        Cost::Known {
            micros: Micros(u64::try_from(micros).unwrap_or(u64::MAX)),
            billing: price.billing,
        }
    }
}

/// Running total of many turns.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostTotal {
    pub known: Micros,
    pub unknown_turns: u32,
    pub subscription_turns: u32,
}

impl CostTotal {
    pub fn add(&mut self, cost: Cost) {
        match cost {
            Cost::Known { micros, .. } => {
                self.known = Micros(self.known.0.saturating_add(micros.0));
            }
            Cost::Unknown => self.unknown_turns = self.unknown_turns.saturating_add(1),
            Cost::Subscription => {
                self.subscription_turns = self.subscription_turns.saturating_add(1);
            }
        }
    }
}

/// Formats an amount as US dollars to the cent, such as "$1,085.74".
/// A non-zero amount under one cent is shown as "<$0.01".
pub fn format_usd(amount: Micros) -> String {
    if amount.0 == 0 {
        return "$0.00".to_owned();
    }
    if u128::from(amount.0) < MICROS_PER_CENT {
        return "<$0.01".to_owned();
    }
    let cents = divide_rounding_half_up(u128::from(amount.0), MICROS_PER_CENT);
    format!("${}.{:02}", group_thousands(cents / 100), cents % 100)
}

/// Formats an amount as US dollars with no rounding, such as "$0.25" or "$0.000001".
/// Prices per million tokens can be smaller than a cent, so they are shown this way.
pub fn format_usd_exact(amount: Micros) -> String {
    let dollars = amount.0 / MICROS_PER_DOLLAR;
    let fraction = format!("{:06}", amount.0 % MICROS_PER_DOLLAR);
    let fraction = fraction.trim_end_matches('0');
    format!("${}.{fraction:0<2}", group_thousands(u128::from(dollars)))
}

fn group_thousands(value: u128) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

fn divide_rounding_half_up(value: u128, divisor: u128) -> u128 {
    value.saturating_add(divisor / 2) / divisor
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price(input: u64, output: u64, cached_input: Option<u64>, billing: Billing) -> Price {
        Price {
            input: Micros(input),
            output: Micros(output),
            cached_input: cached_input.map(Micros),
            billing,
            source: "user".to_owned(),
        }
    }

    fn usage(input: Option<u64>, output: Option<u64>, cached: Option<u64>) -> Usage {
        Usage {
            input_tokens: input,
            output_tokens: output,
            reasoning_tokens: None,
            cached_input_tokens: cached,
        }
    }

    fn metered(micros: u64) -> Cost {
        Cost::Known {
            micros: Micros(micros),
            billing: Billing::Metered,
        }
    }

    /// $3 per million input, $15 per million output, $0.30 per million cached.
    fn table() -> PriceTable {
        let mut table = PriceTable::new();
        table.set(
            "sonnet",
            price(3_000_000, 15_000_000, Some(300_000), Billing::Metered),
        );
        table.set(
            "plain",
            price(3_000_000, 15_000_000, None, Billing::Metered),
        );
        table
    }

    #[test]
    fn three_and_fifteen_dollars_per_million() {
        let table = table();
        // 1M input is $3, 1M output is $15.
        assert_eq!(
            table.cost("sonnet", &usage(Some(1_000_000), Some(1_000_000), None)),
            metered(18_000_000)
        );
        // 1,000 input is 3,000 micros, 500 output is 7,500 micros.
        assert_eq!(
            table.cost("sonnet", &usage(Some(1_000), Some(500), None)),
            metered(10_500)
        );
        assert_eq!(
            table.cost("sonnet", &usage(Some(0), Some(0), None)),
            metered(0)
        );
    }

    #[test]
    fn reasoning_tokens_are_not_added() {
        let mut usage = usage(Some(1_000), Some(500), None);
        usage.reasoning_tokens = Some(400);
        assert_eq!(table().cost("sonnet", &usage), metered(10_500));
    }

    #[test]
    fn rounds_half_up_once_on_the_total() {
        let mut table = PriceTable::new();
        table.set("m", price(1, 1, None, Billing::Metered));
        // 499,999 / 1M rounds down, 500,000 / 1M rounds up.
        assert_eq!(
            table.cost("m", &usage(Some(499_999), Some(0), None)),
            metered(0)
        );
        assert_eq!(
            table.cost("m", &usage(Some(500_000), Some(0), None)),
            metered(1)
        );
        // Two halves add up to one rather than rounding to zero each.
        assert_eq!(
            table.cost("m", &usage(Some(250_000), Some(250_000), None)),
            metered(1)
        );
        assert_eq!(
            table.cost("m", &usage(Some(1_499_999), Some(0), None)),
            metered(1)
        );
        assert_eq!(
            table.cost("m", &usage(Some(1_500_000), Some(0), None)),
            metered(2)
        );
    }

    #[test]
    fn cached_tokens_use_the_cached_price() {
        // 200 uncached at $3 is 600, 800 cached at $0.30 is 240, 100 output at $15 is 1,500.
        assert_eq!(
            table().cost("sonnet", &usage(Some(1_000), Some(100), Some(800))),
            metered(2_340)
        );
    }

    #[test]
    fn cached_tokens_without_a_cached_price_bill_as_input() {
        assert_eq!(
            table().cost("plain", &usage(Some(1_000), Some(100), Some(800))),
            metered(4_500)
        );
    }

    #[test]
    fn cached_greater_than_input_is_capped() {
        // All 1,000 input tokens count as cached at $0.30: 300 plus 1,500 output.
        assert_eq!(
            table().cost("sonnet", &usage(Some(1_000), Some(100), Some(5_000))),
            metered(1_800)
        );
    }

    #[test]
    fn unknown_without_a_price() {
        assert_eq!(
            table().cost("gpt", &usage(Some(1), Some(1), None)),
            Cost::Unknown
        );
    }

    #[test]
    fn unknown_without_token_counts() {
        let table = table();
        assert_eq!(
            table.cost("sonnet", &usage(None, Some(1), None)),
            Cost::Unknown
        );
        assert_eq!(
            table.cost("sonnet", &usage(Some(1), None, None)),
            Cost::Unknown
        );
        assert_eq!(table.cost("sonnet", &Usage::default()), Cost::Unknown);
    }

    #[test]
    fn subscription_ignores_tokens() {
        let mut table = PriceTable::new();
        table.set(
            "plan",
            price(3_000_000, 15_000_000, None, Billing::Subscription),
        );
        assert_eq!(table.cost("plan", &Usage::default()), Cost::Subscription);
        assert_eq!(
            table.cost("plan", &usage(Some(1_000), Some(1_000), None)),
            Cost::Subscription
        );
    }

    #[test]
    fn local_zero_price_is_known_zero() {
        let mut table = PriceTable::new();
        table.set("llama", price(0, 0, None, Billing::Local));
        assert_eq!(
            table.cost("llama", &usage(Some(5_000), Some(5_000), None)),
            Cost::Known {
                micros: Micros(0),
                billing: Billing::Local,
            }
        );
    }

    #[test]
    fn saturates_at_u64_max() {
        let mut table = PriceTable::new();
        table.set("huge", price(u64::MAX, u64::MAX, None, Billing::Metered));
        assert_eq!(
            table.cost("huge", &usage(Some(u64::MAX), Some(u64::MAX), None)),
            metered(u64::MAX)
        );
    }

    #[test]
    fn wildcard_matching() {
        let mut table = PriceTable::new();
        table.set("*", price(1, 1, None, Billing::Metered));
        table.set("claude-*", price(2, 2, None, Billing::Metered));
        table.set("claude-sonnet-*", price(3, 3, None, Billing::Metered));
        table.set("claude-sonnet-4", price(4, 4, None, Billing::Metered));

        fn input(table: &PriceTable, model: &str) -> Option<u64> {
            table.get(model).map(|price| price.input.0)
        }
        assert_eq!(input(&table, "claude-sonnet-4"), Some(4));
        assert_eq!(input(&table, "claude-sonnet-4-5"), Some(3));
        assert_eq!(input(&table, "claude-sonnet-"), Some(3));
        assert_eq!(input(&table, "claude-haiku"), Some(2));
        assert_eq!(input(&table, "gpt-5"), Some(1));

        table.remove("*");
        assert_eq!(input(&table, "gpt-5"), None);
        // A wildcard key is not matched literally by a shorter name.
        assert_eq!(input(&table, "claude"), None);
    }

    #[test]
    fn remove_returns_the_price() {
        let mut table = table();
        assert_eq!(
            table.remove("plain"),
            Some(price(3_000_000, 15_000_000, None, Billing::Metered))
        );
        assert_eq!(table.remove("plain"), None);
        assert!(table.get("plain").is_none());
    }

    #[test]
    fn iter_is_sorted_by_model() {
        let mut table = PriceTable::new();
        for model in ["zeta", "alpha", "mid-*", "beta"] {
            table.set(model, price(0, 0, None, Billing::Local));
        }
        let models: Vec<&str> = table.iter().map(|(model, _)| model).collect();
        assert_eq!(models, ["alpha", "beta", "mid-*", "zeta"]);
    }

    #[test]
    fn set_replaces_an_entry() {
        let mut table = PriceTable::new();
        table.set("m", price(1, 1, None, Billing::Metered));
        table.set("m", price(2, 2, None, Billing::Metered));
        assert_eq!(table.iter().count(), 1);
        assert_eq!(table.get("m").map(|price| price.input), Some(Micros(2)));
    }

    #[test]
    fn cost_total_adds_each_kind() {
        let mut total = CostTotal::default();
        total.add(metered(1_500));
        total.add(Cost::Known {
            micros: Micros(500),
            billing: Billing::Local,
        });
        total.add(Cost::Unknown);
        total.add(Cost::Unknown);
        total.add(Cost::Subscription);
        assert_eq!(
            total,
            CostTotal {
                known: Micros(2_000),
                unknown_turns: 2,
                subscription_turns: 1,
            }
        );

        total.add(metered(u64::MAX));
        assert_eq!(total.known, Micros(u64::MAX));
    }

    #[test]
    fn format_usd_examples() {
        let cases = [
            (0, "$0.00"),
            (1, "<$0.01"),
            (5_000, "<$0.01"),
            (9_999, "<$0.01"),
            (10_000, "$0.01"),
            (14_999, "$0.01"),
            (15_000, "$0.02"),
            (40_000, "$0.04"),
            (1_000_000, "$1.00"),
            (999_995_000, "$1,000.00"),
            (1_085_740_000, "$1,085.74"),
            (1_234_567_890_000, "$1,234,567.89"),
            (u64::MAX, "$18,446,744,073,709.55"),
        ];
        for (micros, expected) in cases {
            assert_eq!(format_usd(Micros(micros)), expected, "{micros}");
        }
    }

    #[test]
    fn format_usd_exact_examples() {
        let cases = [
            (0, "$0.00"),
            (1, "$0.000001"),
            (10_000, "$0.01"),
            (250_000, "$0.25"),
            (300_000, "$0.30"),
            (3_000_000, "$3.00"),
            (15_000_000, "$15.00"),
            (1_234_500, "$1.2345"),
            (1_000_000_000_000, "$1,000,000.00"),
            (u64::MAX, "$18,446,744,073,709.551615"),
        ];
        for (micros, expected) in cases {
            assert_eq!(format_usd_exact(Micros(micros)), expected, "{micros}");
        }
    }

    #[test]
    fn parse_usd_accepts_plain_amounts() {
        let cases = [
            ("3", 3_000_000),
            ("0", 0),
            ("0.25", 250_000),
            ("$15.00", 15_000_000),
            ("0.000001", 1),
            ("  $3.5\n", 3_500_000),
            ("007", 7_000_000),
            ("1.234567", 1_234_567),
            ("18446744073709.551615", u64::MAX),
        ];
        for (text, micros) in cases {
            assert_eq!(Micros::parse_usd(text), Ok(Micros(micros)), "{text:?}");
        }
    }

    #[test]
    fn parse_usd_refuses_anything_else() {
        let cases = [
            "",
            "   ",
            "$",
            ".",
            "3.",
            ".25",
            "-3",
            "+3",
            "$-3",
            "-$3",
            "1,000",
            "1e3",
            "1E-3",
            "0.0000001",
            "1.2.3",
            "$$3",
            "$ 3",
            "3 4",
            "US$3",
            "3usd",
            "0x10",
            "١",
            "NaN",
            "inf",
            "18446744073709.551616",
            "99999999999999999999",
            "184467440737095516150",
        ];
        for text in cases {
            assert_eq!(Micros::parse_usd(text), Err(ParseUsdError), "{text:?}");
        }
    }

    #[test]
    fn price_table_serde_round_trip() {
        let mut table = table();
        table.set("local-*", price(0, 0, None, Billing::Local));
        let json = serde_json::to_string(&table).unwrap();
        let back: PriceTable = serde_json::from_str(&json).unwrap();
        assert_eq!(back, table);
    }
}
