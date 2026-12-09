//! `feeds.toml` plus the environment. Everything secret comes from the
//! environment; nothing secret belongs in the config file.

use std::{fmt, path::Path};

use serde::Deserialize;

/// Which CoinGecko endpoint backs a feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// `/simple/price` — majors, by CoinGecko id.
    SimplePrice,
    /// `/onchain/simple/networks/solana/token_price` — long-tail SPL tokens.
    OnchainToken,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FeedConfig {
    /// Human label, e.g. `SOL/USD`. Also the filename stem for pending/history.
    pub label: String,
    pub source: Source,
    /// Required for [`Source::SimplePrice`].
    #[serde(default)]
    pub coingecko_id: Option<String>,
    /// Required for [`Source::OnchainToken`].
    #[serde(default)]
    pub mint: Option<String>,
    /// Liquidity floor in whole USD. Thin pools are cheap to manipulate, so a
    /// long-tail feed without a floor is an attack surface, not a feature.
    #[serde(default)]
    pub min_liquidity_usd: Option<u64>,
    /// Reject a jump larger than this unless the next read confirms it.
    #[serde(default = "default_max_deviation_pct")]
    pub max_deviation_pct: u32,
}

fn default_max_deviation_pct() -> u32 {
    25
}

#[derive(Debug, Clone, Deserialize)]
pub struct FeedsFile {
    #[serde(rename = "feed")]
    pub feeds: Vec<FeedConfig>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("reading {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("parsing {path}: {source}")]
    Parse {
        path: String,
        #[source]
        source: toml::de::Error,
    },
    #[error("feeds.toml defines no feeds")]
    Empty,
    #[error("feed {label:?}: {problem}")]
    Invalid { label: String, problem: String },
    #[error("feeds {first:?} and {second:?} share the label; labels name their state files")]
    DuplicateLabel { first: String, second: String },
}

impl FeedConfig {
    /// The 32-byte `feed_id` committed to in every signed message.
    ///
    /// Derived from the label so it is stable across restarts and readable in
    /// logs, and domain-separated so it cannot collide with another hash in the
    /// protocol.
    pub fn feed_id(&self) -> [u8; 32] {
        pq_core::feed_id_from_label(&self.label)
    }

    /// Identifier used in the CoinGecko request for this feed.
    pub fn source_key(&self) -> &str {
        match self.source {
            Source::SimplePrice => self.coingecko_id.as_deref().unwrap_or_default(),
            Source::OnchainToken => self.mint.as_deref().unwrap_or_default(),
        }
    }

    /// Filename stem for `pending/` and `history/`. Labels contain `/`, which
    /// would silently create a subdirectory.
    pub fn slug(&self) -> String {
        self.label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect()
    }

    fn validate(&self) -> Result<(), ConfigError> {
        let problem = match self.source {
            Source::SimplePrice if self.coingecko_id.as_deref().unwrap_or("").is_empty() => {
                Some("source = \"simple_price\" needs a coingecko_id")
            }
            Source::OnchainToken if self.mint.as_deref().unwrap_or("").is_empty() => {
                Some("source = \"onchain_token\" needs a mint")
            }
            // A long-tail feed without a liquidity floor is the exact hole the
            // floor exists to close, so refuse to start rather than warn.
            Source::OnchainToken if self.min_liquidity_usd.is_none() => {
                Some("source = \"onchain_token\" needs min_liquidity_usd")
            }
            _ if self.max_deviation_pct == 0 || self.max_deviation_pct > 100 => {
                Some("max_deviation_pct must be in 1..=100")
            }
            _ => None,
        };
        match problem {
            Some(problem) => Err(ConfigError::Invalid {
                label: self.label.clone(),
                problem: problem.to_string(),
            }),
            None => Ok(()),
        }
    }
}

impl fmt::Display for FeedConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.label, self.source_key())
    }
}

/// Load and validate `feeds.toml`.
pub fn load_feeds(path: impl AsRef<Path>) -> Result<Vec<FeedConfig>, ConfigError> {
    let path = path.as_ref();
    let display = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: display.clone(),
        source,
    })?;
    parse_feeds(&text, &display)
}

/// Split from [`load_feeds`] so the validation rules are testable without a file.
pub fn parse_feeds(text: &str, path: &str) -> Result<Vec<FeedConfig>, ConfigError> {
    let parsed: FeedsFile = toml::from_str(text).map_err(|source| ConfigError::Parse {
        path: path.to_string(),
        source,
    })?;
    if parsed.feeds.is_empty() {
        return Err(ConfigError::Empty);
    }
    for feed in &parsed.feeds {
        feed.validate()?;
    }
    // Two feeds sharing a slug would share pending/ and history/ files, and the
    // write-ahead record is what prevents double-signing a one-time key.
    for (i, a) in parsed.feeds.iter().enumerate() {
        for b in &parsed.feeds[i + 1..] {
            if a.slug() == b.slug() {
                return Err(ConfigError::DuplicateLabel {
                    first: a.label.clone(),
                    second: b.label.clone(),
                });
            }
        }
    }
    Ok(parsed.feeds)
}
