//! A small Solana JSON-RPC client: four methods, over the HTTP client we
//! already have.
//!
//! `solana-client` would do this, but it pulls a very large dependency tree for
//! `getAccountInfo`, `getLatestBlockhash`, `sendTransaction` and
//! `getSignatureStatuses`. Keeping it to those four keeps the publisher's build
//! fast and its lockfile boring.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::Deserialize;
use serde_json::json;

/// Pull the useful lines out of a program log dump.
///
/// A failed simulation returns a dozen lines of invoke/consumed noise around
/// one line that names the error. Showing only the `Program log:` lines keeps
/// the signal.
fn format_logs(logs: &Option<Vec<String>>) -> String {
    match logs {
        None => String::new(),
        Some(logs) => {
            let interesting: Vec<&str> = logs
                .iter()
                .filter(|l| l.starts_with("Program log:") || l.contains("Error Code:"))
                .map(|l| l.trim_start_matches("Program log: "))
                .collect();
            if interesting.is_empty() {
                String::new()
            } else {
                format!("\n  {}", interesting.join("\n  "))
            }
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{method}: {source}")]
    Http {
        method: &'static str,
        #[source]
        source: reqwest::Error,
    },
    #[error("{method}: HTTP {status}: {body}")]
    Status {
        method: &'static str,
        status: u16,
        body: String,
    },
    #[error("{method}: {message} (code {code}){}", format_logs(program_logs))]
    Rpc {
        method: &'static str,
        code: i64,
        message: String,
        /// The program's logs, when the RPC supplied them.
        program_logs: Option<Vec<String>>,
    },
    #[error("{method}: decoding response: {source}")]
    Decode {
        method: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("{method}: account data was not valid base64: {source}")]
    Base64 {
        method: &'static str,
        #[source]
        source: base64::DecodeError,
    },
    #[error("account {address} does not exist")]
    NoAccount { address: String },
}

#[derive(Deserialize)]
struct Envelope<T> {
    result: Option<T>,
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct RpcError {
    code: i64,
    message: String,
    /// Simulation failures carry the program's own logs here. Anchor prints the
    /// error *name* in those logs, so surfacing them turns an opaque
    /// "custom program error: 0x177d" into "Error Code: DailyLimitExceeded".
    #[serde(default)]
    data: Option<RpcErrorData>,
}

#[derive(Deserialize)]
struct RpcErrorData {
    #[serde(default)]
    logs: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ValueOf<T> {
    value: T,
}

#[derive(Deserialize)]
struct AccountValue {
    /// `[data, encoding]`.
    data: (String, String),
    owner: String,
    lamports: u64,
}

/// An account as fetched. `owner` lets the caller confirm the account really
/// belongs to the program it expects before trusting `data`.
#[derive(Debug, Clone)]
pub struct FetchedAccount {
    pub data: Vec<u8>,
    pub owner: String,
    pub lamports: u64,
}

#[derive(Deserialize)]
struct BlockhashValue {
    blockhash: String,
    #[serde(rename = "lastValidBlockHeight")]
    last_valid_block_height: u64,
}

/// Confirmation state of a submitted transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirmation {
    /// Not seen yet. Either still propagating or dropped.
    Unknown,
    /// Landed. `err` is the transaction's own error, if it failed on-chain.
    Landed { status: String, err: Option<String> },
}

pub struct Rpc {
    http: reqwest::Client,
    url: String,
}

impl Rpc {
    pub fn new(http: reqwest::Client, url: impl Into<String>) -> Self {
        Self {
            http,
            url: url.into(),
        }
    }

    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: &'static str,
        params: serde_json::Value,
    ) -> Result<T, Error> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let response = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .map_err(|source| Error::Http { method, source })?;

        let status = response.status();
        let text = response
            .text()
            .await
            .map_err(|source| Error::Http { method, source })?;
        if !status.is_success() {
            // A rate-limited public endpoint answers 429 here, which is the
            // most likely failure for a per-minute loop on api.devnet.
            return Err(Error::Status {
                method,
                status: status.as_u16(),
                body: text.chars().take(400).collect(),
            });
        }

        let envelope: Envelope<T> =
            serde_json::from_str(&text).map_err(|source| Error::Decode { method, source })?;
        if let Some(e) = envelope.error {
            return Err(Error::Rpc {
                method,
                code: e.code,
                message: e.message,
                program_logs: e.data.and_then(|d| d.logs),
            });
        }
        envelope.result.ok_or_else(|| Error::Rpc {
            method,
            code: 0,
            message: "response had neither result nor error".into(),
            program_logs: None,
        })
    }

    /// Raw account data, base64-decoded, with its owner and balance.
    pub async fn account(&self, address: &str) -> Result<FetchedAccount, Error> {
        const METHOD: &str = "getAccountInfo";
        let result: ValueOf<Option<AccountValue>> = self
            .call(
                "getAccountInfo",
                json!([address, {"encoding": "base64", "commitment": "confirmed"}]),
            )
            .await?;
        let value = result.value.ok_or_else(|| Error::NoAccount {
            address: address.to_string(),
        })?;
        let data = B64
            .decode(value.data.0.as_bytes())
            .map_err(|source| Error::Base64 {
                method: METHOD,
                source,
            })?;
        Ok(FetchedAccount {
            data,
            owner: value.owner,
            lamports: value.lamports,
        })
    }

    /// Latest blockhash and the height past which it expires.
    pub async fn latest_blockhash(&self) -> Result<(String, u64), Error> {
        let result: ValueOf<BlockhashValue> = self
            .call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))
            .await?;
        Ok((result.value.blockhash, result.value.last_valid_block_height))
    }

    /// Submit a signed transaction. Preflight stays on: it turns a doomed
    /// transaction into an error here rather than a spent key position.
    pub async fn send_transaction(&self, wire: &[u8]) -> Result<String, Error> {
        self.call(
            "sendTransaction",
            json!([
                B64.encode(wire),
                {"encoding": "base64", "preflightCommitment": "confirmed", "maxRetries": 3}
            ]),
        )
        .await
    }

    pub async fn confirmation(&self, signature: &str) -> Result<Confirmation, Error> {
        #[derive(Deserialize)]
        struct Status {
            #[serde(rename = "confirmationStatus")]
            confirmation_status: Option<String>,
            err: Option<serde_json::Value>,
        }
        let result: ValueOf<Vec<Option<Status>>> = self
            .call(
                "getSignatureStatuses",
                json!([[signature], {"searchTransactionHistory": true}]),
            )
            .await?;
        Ok(match result.value.into_iter().next().flatten() {
            None => Confirmation::Unknown,
            Some(s) => Confirmation::Landed {
                status: s.confirmation_status.unwrap_or_else(|| "processed".into()),
                err: s.err.map(|e| e.to_string()),
            },
        })
    }

    pub async fn block_height(&self) -> Result<u64, Error> {
        self.call("getBlockHeight", json!([{"commitment": "confirmed"}]))
            .await
    }
}

/// `SetComputeUnitLimit`, hand-encoded.
///
/// Verification measured at 34,319 CU, so the 200,000 default would be fine —
/// but requesting a realistic limit is what lets the scheduler pack the block,
/// and `docs/measurements.md` records the transaction size *with* this
/// instruction present, so removing it would change the budget.
pub fn compute_unit_limit_data(units: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity(5);
    data.push(0x02); // SetComputeUnitLimit
    data.extend_from_slice(&units.to_le_bytes());
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn r1_compute_budget_instruction_is_the_documented_encoding() {
        // Discriminant 2, then a little-endian u32.
        assert_eq!(
            compute_unit_limit_data(60_000),
            vec![0x02, 0x60, 0xea, 0, 0]
        );
        assert_eq!(u32::from_le_bytes([0x60, 0xea, 0, 0]), 60_000);
    }

    #[test]
    fn r2_an_rpc_error_is_surfaced_not_swallowed() {
        let body = r#"{"jsonrpc":"2.0","error":{"code":-32002,
            "message":"Transaction simulation failed: Error processing Instruction 0"},"id":1}"#;
        let envelope: Envelope<serde_json::Value> = serde_json::from_str(body).unwrap();
        assert!(envelope.result.is_none());
        let e = envelope.error.unwrap();
        assert_eq!(e.code, -32002);
        assert!(e.message.contains("simulation failed"));
    }

    #[test]
    fn r3_account_response_shape() {
        let body = r#"{"jsonrpc":"2.0","result":{"context":{"slot":531142978},
            "value":{"data":["AQID","base64"],"executable":false,"lamports":1447680,
            "owner":"D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD","rentEpoch":0,
            "space":166}},"id":1}"#;
        let env: Envelope<ValueOf<Option<AccountValue>>> = serde_json::from_str(body).unwrap();
        let value = env.result.unwrap().value.unwrap();
        assert_eq!(B64.decode(value.data.0).unwrap(), vec![1, 2, 3]);
        assert_eq!(value.owner, "D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD");
    }

    #[test]
    fn r4_a_missing_account_is_distinguishable_from_an_error() {
        // getAccountInfo returns value: null for an address that does not
        // exist. That means "run init-feeds", not "the RPC failed".
        let body = r#"{"jsonrpc":"2.0","result":{"context":{"slot":1},"value":null},"id":1}"#;
        let env: Envelope<ValueOf<Option<AccountValue>>> = serde_json::from_str(body).unwrap();
        assert!(env.result.unwrap().value.is_none());
    }

    #[test]
    fn r5_signature_status_shapes() {
        let pending = r#"{"jsonrpc":"2.0","result":{"context":{"slot":1},"value":[null]},"id":1}"#;
        let env: Envelope<ValueOf<Vec<Option<serde_json::Value>>>> =
            serde_json::from_str(pending).unwrap();
        assert!(env.result.unwrap().value[0].is_none());

        let landed = r#"{"jsonrpc":"2.0","result":{"context":{"slot":1},"value":[
            {"confirmationStatus":"confirmed","confirmations":1,"err":null,"slot":531}]},"id":1}"#;
        let env: Envelope<ValueOf<Vec<Option<serde_json::Value>>>> =
            serde_json::from_str(landed).unwrap();
        let v = env.result.unwrap();
        assert_eq!(
            v.value[0].as_ref().unwrap()["confirmationStatus"],
            "confirmed"
        );
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;

    /// A real devnet response: the vault's daily cap refusing a withdrawal.
    /// Built with `json!` rather than a raw string, because the log lines
    /// contain punctuation that makes a multi-line literal easy to get wrong.
    fn simulation_failure() -> serde_json::Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32002,
                "message": "Transaction simulation failed: Error processing Instruction 0: custom program error: 0x177d",
                "data": {
                    "err": {"InstructionError": [0, {"Custom": 6013}]},
                    "unitsConsumed": 11234,
                    "logs": [
                        "Program D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD invoke [1]",
                        "Program log: Instruction: WithdrawEd25519",
                        "Program log: AnchorError thrown in programs/permafrost/src/instructions/withdraw_ed25519.rs:88. Error Code: DailyLimitExceeded. Error Number: 6013. Error Message: withdrawal would exceed the daily USD allowance.",
                        "Program D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD consumed 11234 of 200000 compute units",
                        "Program D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD failed: custom program error: 0x177d"
                    ]
                }
            }
        })
    }

    #[test]
    fn r6_a_simulation_failure_surfaces_the_error_name_not_just_a_hex_code() {
        let envelope: Envelope<serde_json::Value> =
            serde_json::from_value(simulation_failure()).unwrap();
        let e = envelope.error.expect("an error");
        let logs = e.data.and_then(|d| d.logs);
        let rendered = Error::Rpc {
            method: "sendTransaction",
            code: e.code,
            message: e.message,
            program_logs: logs,
        }
        .to_string();

        // The hex code alone is useless to whoever is reading the terminal.
        assert!(
            rendered.contains("Error Code: DailyLimitExceeded"),
            "got: {rendered}"
        );
        assert!(rendered.contains("Instruction: WithdrawEd25519"));
        // The invoke/consumed noise is dropped.
        assert!(!rendered.contains("consumed 11234"));
    }

    #[test]
    fn r7_an_error_without_logs_still_renders() {
        let rendered = Error::Rpc {
            method: "getAccountInfo",
            code: -32602,
            message: "Invalid param".into(),
            program_logs: None,
        }
        .to_string();
        assert_eq!(rendered, "getAccountInfo: Invalid param (code -32602)");
    }
}
