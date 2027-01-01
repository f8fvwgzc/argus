//! The price table. Amounts of money are never built in: they change, they differ per
//! model and contract, and a stale built-in number would make every report quietly
//! wrong. Built in is only how the prices of one model relate to each other
//! ([`Weights::of_model`]), for figures that say they are calculated.

use crate::codex::TokenUsage;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// The configuration file, looked up in the repository root. The old name, `lge.toml`, is
/// read when this one is missing.
pub const CONFIG_FILE: &str = argus_core::names::CONFIG_FILE;

/// Price per million tokens, in whatever currency the user wrote them in. The
/// numbers below only show the form; they are nobody's price list.
///
/// ```toml
/// [prices]
/// input_per_mtok = 7.0
/// cached_input_per_mtok = 0.7
/// output_per_mtok = 21.0
/// ```
///
/// There is no reasoning price: reasoning tokens are part of the output tokens
/// and are billed as output.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Prices {
    /// Input tokens that were not read from the cache.
    pub input_per_mtok: f64,
    /// Input tokens that were read from the cache.
    pub cached_input_per_mtok: f64,
    /// Output tokens, reasoning included.
    pub output_per_mtok: f64,
}

impl Prices {
    /// Cost of the given tokens. Input is split into its cached and uncached
    /// part; reasoning is not added, because it is already inside the output.
    pub fn cost(&self, usage: &TokenUsage) -> f64 {
        let cached = usage.cached_input_tokens.clamp(0, usage.input_tokens.max(0));
        let uncached = usage.input_tokens.max(0) - cached;
        let output = usage.output_tokens.max(0);
        (uncached as f64 * self.input_per_mtok
            + cached as f64 * self.cached_input_per_mtok
            + output as f64 * self.output_per_mtok)
            / 1_000_000.0
    }

    /// A negative or non-finite price would turn the cost columns into nonsense
    /// without any visible sign, so it is refused when the file is loaded.
    fn validate(&self) -> Result<()> {
        let named = [
            ("input_per_mtok", self.input_per_mtok),
            ("cached_input_per_mtok", self.cached_input_per_mtok),
            ("output_per_mtok", self.output_per_mtok),
        ];
        for (name, price) in named {
            if !price.is_finite() || price < 0.0 {
                bail!("prices.{name} must be a non-negative number, found {price}");
            }
        }
        Ok(())
    }
}

/// What a token costs, as a share of an uncached input token of the same model. Costs
/// with it are in uncached input tokens, not in money.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Weights {
    pub cached: f64,
    /// Always 1: the unit.
    pub uncached: f64,
    /// Thinking included: it is billed as output.
    pub output: f64,
}

/// OpenAI's public prices of December 2026 (the API's and those in Codex credits have the
/// same ratios), by how the name of a model begins; the first that fits counts.
const RATIOS: [(&str, Weights); 5] = [
    ("gpt-6.", Weights::new(0.05, 5.0)),
    ("gpt-6", Weights::new(0.1, 5.0)),
    ("gpt-5.6", Weights::new(0.1, 6.0)),
    ("gpt-5.5", Weights::new(0.1, 6.0)),
    ("gpt-5.4", Weights::new(0.1, 6.0)),
];

impl Weights {
    pub const fn new(cached: f64, output: f64) -> Weights {
        Weights {
            cached,
            uncached: 1.0,
            output,
        }
    }

    /// The ratios of a model; those of GPT-5.3 and older for a name that is not known. The
    /// higher price of a request with more than 272,000 input tokens is not in them.
    pub fn of_model(model: &str) -> Weights {
        // A gateway may put its own name in front: `openai/gpt-6.2-sol`.
        let name = model.rsplit('/').next().unwrap_or(model);
        RATIOS
            .iter()
            .find(|(start, _)| name.starts_with(start))
            .map_or(Weights::new(0.1, 8.0), |(_, weights)| *weights)
    }

    /// The cost in uncached input tokens. `cached` is a part of `input`.
    pub fn cost(&self, input: i64, cached: i64, output: i64) -> f64 {
        let cached = cached.clamp(0, input.max(0));
        self.cached * cached as f64 + self.uncached * (input - cached) as f64 + self.output * output as f64
    }
}

/// Whether `model` runs on this computer: Argus gives those a name that begins so. Nobody is paid
/// for what it reads and writes, so the figures of a provider leave it out.
pub fn is_local(model: &str) -> bool {
    model.starts_with("local/")
}

/// The part of `argus.toml` this crate reads. Other tables belong to other crates
/// and are ignored here.
#[derive(Deserialize)]
struct ConfigFile {
    prices: Option<Prices>,
}

/// Reads the `[prices]` table of `<root>/argus.toml`, or of `<root>/lge.toml` when only that exists.
///
/// `Ok(None)` when the file or the table is absent: no prices configured means no
/// cost columns. A table that is present but incomplete or invalid is an error,
/// not `None`, so a typo cannot silently switch the cost columns off.
pub fn load_prices(root: &Path) -> Result<Option<Prices>> {
    let path = argus_core::names::config_path(root);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let config: ConfigFile = toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    let Some(prices) = config.prices else {
        return Ok(None);
    };
    prices.validate().with_context(|| format!("in {}", path.display()))?;
    Ok(Some(prices))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root_with(config: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILE), config).unwrap();
        dir
    }

    fn error_of(config: &str) -> String {
        format!("{:#}", load_prices(root_with(config).path()).unwrap_err())
    }

    #[test]
    fn no_file_means_no_prices() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_prices(dir.path()).unwrap(), None);
        assert_eq!(load_prices(&dir.path().join("no-such-dir")).unwrap(), None);
    }

    #[test]
    fn file_without_prices_table_means_no_prices() {
        assert_eq!(load_prices(root_with("").path()).unwrap(), None);
        let other = "[checks]\ntest = \"cargo test\"\n\n[router]\nversion = 1\n";
        assert_eq!(load_prices(root_with(other).path()).unwrap(), None);
    }

    #[test]
    fn prices_table_is_read() {
        let config = "[checks]\ntest = \"pytest\"\n\n[prices]\ninput_per_mtok = 7.25\ncached_input_per_mtok = 0.725\noutput_per_mtok = 21.0\n";
        let prices = load_prices(root_with(config).path()).unwrap();
        assert_eq!(
            prices,
            Some(Prices {
                input_per_mtok: 7.25,
                cached_input_per_mtok: 0.725,
                output_per_mtok: 21.0,
            })
        );
    }

    #[test]
    fn whole_numbers_and_zero_are_valid_prices() {
        let config = "[prices]\ninput_per_mtok = 2\ncached_input_per_mtok = 0\noutput_per_mtok = 8\n";
        let prices = load_prices(root_with(config).path()).unwrap().unwrap();
        assert_eq!(
            (
                prices.input_per_mtok,
                prices.cached_input_per_mtok,
                prices.output_per_mtok
            ),
            (2.0, 0.0, 8.0)
        );
    }

    #[test]
    fn incomplete_table_is_an_error_naming_the_key() {
        let err = error_of("[prices]\ninput_per_mtok = 7.25\noutput_per_mtok = 21.0\n");
        assert!(err.contains("cached_input_per_mtok"), "{err}");
        assert!(err.contains(CONFIG_FILE), "{err}");
        assert!(error_of("[prices]\n").contains("input_per_mtok"));
    }

    #[test]
    fn negative_infinite_and_non_numeric_prices_are_errors() {
        let table = |input: &str| {
            format!("[prices]\ninput_per_mtok = {input}\ncached_input_per_mtok = 0.1\noutput_per_mtok = 1.0\n")
        };
        assert!(error_of(&table("-1.0")).contains("prices.input_per_mtok"));
        assert!(error_of(&table("inf")).contains("prices.input_per_mtok"));
        assert!(error_of(&table("nan")).contains("prices.input_per_mtok"));
        assert!(error_of(&table("\"cheap\"")).contains(CONFIG_FILE));
        let negative_output = "[prices]\ninput_per_mtok = 1\ncached_input_per_mtok = 1\noutput_per_mtok = -3\n";
        assert!(error_of(negative_output).contains("prices.output_per_mtok"));
    }

    #[test]
    fn invalid_toml_is_an_error() {
        assert!(error_of("[prices\ninput_per_mtok = ").contains(CONFIG_FILE));
        assert!(error_of("prices = 3\n").contains(CONFIG_FILE));
    }

    #[test]
    fn cost_bills_cached_and_uncached_input_apart_and_reasoning_as_output() {
        let prices = Prices {
            input_per_mtok: 2.0,
            cached_input_per_mtok: 0.5,
            output_per_mtok: 10.0,
        };
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            cached_input_tokens: 400_000,
            reasoning_tokens: 150_000,
            output_tokens: 200_000,
        };
        // 600,000 uncached at 2.0 + 400,000 cached at 0.5 + 200,000 output at 10.0.
        // The 150,000 reasoning tokens are inside the output and cost nothing extra.
        assert!((prices.cost(&usage) - 3.4).abs() < 1e-12, "{}", prices.cost(&usage));
        assert_eq!(prices.cost(&TokenUsage::default()), 0.0);
    }

    #[test]
    fn cost_never_bills_more_cached_tokens_than_there_was_input() {
        let prices = Prices {
            input_per_mtok: 2.0,
            cached_input_per_mtok: 1.0,
            output_per_mtok: 0.0,
        };
        let odd = TokenUsage {
            input_tokens: 1_000_000,
            cached_input_tokens: 5_000_000,
            reasoning_tokens: 0,
            output_tokens: -7,
        };
        assert!((prices.cost(&odd) - 1.0).abs() < 1e-12, "{}", prices.cost(&odd));
    }

    #[test]
    fn each_model_is_weighed_by_its_own_public_prices() {
        // Dollars per million tokens: uncached input, cached input, output.
        let listed = [
            ("gpt-6.3-astra", 8.0, 0.4, 40.0),
            ("gpt-6.2-sol", 2.0, 0.1, 10.0),
            ("gpt-6.1-sol", 2.0, 0.1, 10.0),
            ("gpt-6.1-terra", 1.0, 0.05, 5.0),
            ("gpt-6-astra", 10.0, 1.0, 50.0),
            ("gpt-6-sol", 2.0, 0.2, 10.0),
            ("gpt-6-luna", 0.1, 0.01, 0.5),
            ("gpt-5.6-sol", 5.0, 0.5, 30.0),
            ("gpt-5.6-luna", 0.2, 0.02, 1.2),
            ("gpt-5.5", 5.0, 0.5, 30.0),
            ("gpt-5.4-mini", 0.75, 0.075, 4.5),
            ("gpt-5.2", 1.75, 0.175, 14.0),
        ];
        for (model, input, cached, output) in listed {
            let w = Weights::of_model(model);
            assert!((w.cached - cached / input).abs() < 1e-9, "{model}: {w:?}");
            assert!((w.output - output / input).abs() < 1e-9, "{model}: {w:?}");
            assert_eq!(w.uncached, 1.0);
        }
        // Through a gateway, with a date behind, and names nobody knows.
        for model in ["openai/gpt-6.2-sol", "gpt-6.2-sol-2026-11-12"] {
            assert_eq!(Weights::of_model(model), Weights::new(0.05, 5.0), "{model}");
        }
        for model in ["", "codex-auto-review", "my-gpt-6.2-sol", "o4-mini"] {
            assert_eq!(Weights::of_model(model), Weights::new(0.1, 8.0), "{model}");
        }
    }

    #[test]
    fn a_weighed_cost_never_counts_more_cached_tokens_than_there_was_input() {
        let w = Weights::new(0.05, 5.0);
        assert!((w.cost(1_000, 800, 10) - (40.0 + 200.0 + 50.0)).abs() < 1e-9);
        assert!((w.cost(1_000, 5_000, 0) - 50.0).abs() < 1e-9);
        assert_eq!(w.cost(0, 5_000, 0), 0.0);
    }
}
