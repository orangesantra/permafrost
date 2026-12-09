//! Write-ahead records and attestation history.
//!
//! This module is what keeps a one-time key one-time. The sequence from
//! `plan.md` §5.2 is: sign, **persist**, broadcast. If the process dies after
//! broadcasting but before confirming, the next run finds the pending record
//! and rebroadcasts *that exact payload*. It never signs again at the same
//! position, because two signatures from one Winternitz key let anyone forge a
//! third.
//!
//! Signing is reproducible (`docs/decisions.md` D9), so in principle the
//! payload could be rebuilt. In practice it only reproduces for the *same*
//! inputs, and a restarted publisher fetches a fresh price. The record is what
//! makes the retry a rebroadcast rather than a new signature.

use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{op} {path}: {source}")]
    Io {
        op: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("pending record {path} is not readable JSON: {source}")]
    Corrupt {
        path: String,
        #[source]
        source: serde_json::Error,
    },
}

fn io<'a>(op: &'static str, path: &'a Path) -> impl FnOnce(std::io::Error) -> Error + 'a {
    move |source| Error::Io {
        op,
        path: path.display().to_string(),
        source,
    }
}

/// Where a price came from, carried into the attestation so a third party can
/// re-fetch and compare.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceInfo {
    pub endpoint: String,
    /// The literal text CoinGecko returned, before parsing.
    pub raw_price: String,
    pub last_updated_at: Option<i64>,
}

/// A signed update that has not yet been confirmed on-chain.
///
/// Holds everything needed to rebuild the identical transaction, so a retry
/// requires no signing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingUpdate {
    pub feed: String,
    pub feed_label: String,
    pub seq: u64,
    pub price: i64,
    pub expo: i32,
    pub liquidity_usd: u64,
    pub source_ts: i64,
    pub publish_ts: i64,
    pub next_key_hex: String,
    pub wots_sig_hex: String,
    pub mldsa_sig_hex: String,
    pub payload_hex: String,
    pub coingecko: SourceInfo,
    pub signed_at: i64,
}

/// A confirmed update, as served by `GET /feeds/:address/latest` (§5.4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attestation {
    pub feed: String,
    pub feed_label: String,
    pub seq: u64,
    pub payload_hex: String,
    pub mldsa_pubkey_hex: String,
    pub mldsa_sig_hex: String,
    pub wots_sig_hex: String,
    pub tx_signature: String,
    pub coingecko: SourceInfo,
    pub price: i64,
    pub expo: i32,
    pub publish_ts: i64,
}

/// What to do about a pending record, given the feed's on-chain `seq`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resume {
    /// No pending record; sign new work.
    Fresh,
    /// The chain is still at this position: rebroadcast the stored payload and
    /// sign nothing.
    Rebroadcast(Box<PendingUpdate>),
    /// The chain moved past it, so it landed. Record it and continue.
    AlreadyLanded(Box<PendingUpdate>),
    /// The record is for a position the chain has not reached. Either the
    /// record belongs to a different seed or feed, or the feed was replaced.
    /// Refuse rather than guess: signing here could duplicate a position.
    Inconsistent { pending_seq: u64, on_chain_seq: u64 },
}

/// Decide what a pending record means. Pure, so the rule is testable.
pub fn classify(pending: Option<PendingUpdate>, on_chain_seq: u64) -> Resume {
    match pending {
        None => Resume::Fresh,
        Some(p) if on_chain_seq == p.seq => Resume::Rebroadcast(Box::new(p)),
        Some(p) if on_chain_seq > p.seq => Resume::AlreadyLanded(Box::new(p)),
        Some(p) => Resume::Inconsistent {
            pending_seq: p.seq,
            on_chain_seq,
        },
    }
}

pub struct Store {
    pending_dir: PathBuf,
    history_dir: PathBuf,
}

impl Store {
    /// Create `<root>/pending` and `<root>/history`.
    pub fn open(root: impl AsRef<Path>) -> Result<Self, Error> {
        let root = root.as_ref();
        let pending_dir = root.join("pending");
        let history_dir = root.join("history");
        for dir in [&pending_dir, &history_dir] {
            fs::create_dir_all(dir).map_err(io("creating", dir))?;
        }
        Ok(Self {
            pending_dir,
            history_dir,
        })
    }

    fn pending_path(&self, slug: &str) -> PathBuf {
        self.pending_dir.join(format!("{slug}.json"))
    }

    fn history_path(&self, slug: &str) -> PathBuf {
        self.history_dir.join(format!("{slug}.jsonl"))
    }

    pub fn read_pending(&self, slug: &str) -> Result<Option<PendingUpdate>, Error> {
        let path = self.pending_path(slug);
        match fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io("reading", &path)(e)),
            // A corrupt record is never silently discarded: it may be the only
            // evidence that a position was already signed.
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|source| Error::Corrupt {
                    path: path.display().to_string(),
                    source,
                }),
        }
    }

    /// Persist a pending record durably, before the transaction is broadcast.
    ///
    /// Writes a temporary file, fsyncs it, renames it into place, then fsyncs
    /// the directory. Rename is atomic on POSIX, so a crash can leave the old
    /// record or the new one but never a half-written one.
    pub fn write_pending(&self, slug: &str, update: &PendingUpdate) -> Result<(), Error> {
        let final_path = self.pending_path(slug);
        let tmp_path = self.pending_dir.join(format!("{slug}.json.tmp"));
        let json = serde_json::to_vec_pretty(update).expect("PendingUpdate serialises");

        let mut file = File::create(&tmp_path).map_err(io("creating", &tmp_path))?;
        file.write_all(&json).map_err(io("writing", &tmp_path))?;
        // Without this the bytes may sit in the page cache, and a power loss
        // would lose the one record proving the position was signed.
        file.sync_all().map_err(io("fsyncing", &tmp_path))?;
        drop(file);
        fs::rename(&tmp_path, &final_path).map_err(io("renaming", &tmp_path))?;
        self.sync_dir(&self.pending_dir)
    }

    /// Append the attestation, then drop the pending record.
    ///
    /// History first: if this crashes in between, the pending record survives
    /// and the next run sees the chain has moved past it. The reverse order
    /// would lose the attestation.
    pub fn finalize(&self, slug: &str, attestation: &Attestation) -> Result<(), Error> {
        self.append_history(slug, attestation)?;
        let path = self.pending_path(slug);
        // Already gone is success: `AlreadyLanded` finalises a record whose
        // transaction confirmed before a restart, and that path must be
        // repeatable.
        if let Err(e) = fs::remove_file(&path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(io("removing", &path)(e));
            }
        }
        self.sync_dir(&self.pending_dir)
    }

    pub fn append_history(&self, slug: &str, attestation: &Attestation) -> Result<(), Error> {
        let path = self.history_path(slug);
        let line = serde_json::to_string(attestation).expect("Attestation serialises");
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(io("opening", &path))?;
        file.write_all(line.as_bytes())
            .and_then(|()| file.write_all(b"\n"))
            .map_err(io("appending to", &path))?;
        file.sync_all().map_err(io("fsyncing", &path))
    }

    /// Most recent attestations, newest first.
    pub fn read_history(&self, slug: &str, limit: usize) -> Result<Vec<Attestation>, Error> {
        let path = self.history_path(slug);
        let file = match File::open(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io("opening", &path)(e)),
            Ok(f) => f,
        };
        let mut out = Vec::new();
        for line in BufReader::new(file).lines() {
            let line = line.map_err(io("reading", &path))?;
            if line.trim().is_empty() {
                continue;
            }
            // One unparseable line must not hide the rest of the history, so a
            // bad record is skipped with a warning rather than failing the read.
            match serde_json::from_str::<Attestation>(&line) {
                Ok(a) => out.push(a),
                Err(e) => {
                    tracing::warn!("{}: skipping unreadable history line: {e}", path.display())
                }
            }
        }
        out.reverse();
        out.truncate(limit);
        Ok(out)
    }

    /// fsync a directory so a rename or unlink is durable, not just visible.
    fn sync_dir(&self, dir: &Path) -> Result<(), Error> {
        File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(io("fsyncing", dir))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(seq: u64) -> PendingUpdate {
        PendingUpdate {
            feed: "FeEd11111111111111111111111111111111111111".into(),
            feed_label: "SPCX/USD".into(),
            seq,
            price: 132_218_473,
            expo: -6,
            liquidity_usd: 4_367_414,
            source_ts: 1_765_238_400,
            publish_ts: 1_765_238_430,
            next_key_hex: "ab".repeat(41),
            wots_sig_hex: "cd".repeat(849),
            mldsa_sig_hex: "ef".repeat(3309),
            payload_hex: "12".repeat(181),
            coingecko: SourceInfo {
                endpoint: "/onchain/simple/networks/solana/token_price/SPCX".into(),
                raw_price: "132.21847398322933838159397185020929401509874".into(),
                last_updated_at: None,
            },
            signed_at: 1_765_238_430,
        }
    }

    fn attestation(seq: u64) -> Attestation {
        let p = pending(seq);
        Attestation {
            feed: p.feed,
            feed_label: p.feed_label,
            seq,
            payload_hex: p.payload_hex,
            mldsa_pubkey_hex: "99".repeat(1952),
            mldsa_sig_hex: p.mldsa_sig_hex,
            wots_sig_hex: p.wots_sig_hex,
            tx_signature: format!("tx-for-seq-{seq}"),
            coingecko: p.coingecko,
            price: p.price,
            expo: p.expo,
            publish_ts: p.publish_ts,
        }
    }

    #[test]
    fn t1_classify_covers_every_relation_between_record_and_chain() {
        assert_eq!(classify(None, 5), Resume::Fresh);
        // Chain still at the signed position: the transaction never landed.
        assert_eq!(
            classify(Some(pending(5)), 5),
            Resume::Rebroadcast(Box::new(pending(5)))
        );
        // Chain moved on: it landed, we just never saw the confirmation.
        assert_eq!(
            classify(Some(pending(5)), 6),
            Resume::AlreadyLanded(Box::new(pending(5)))
        );
        // A record ahead of the chain cannot be explained; refuse rather than
        // risk signing a position twice.
        assert_eq!(
            classify(Some(pending(9)), 5),
            Resume::Inconsistent {
                pending_seq: 9,
                on_chain_seq: 5
            }
        );
    }

    #[test]
    fn t2_a_pending_record_round_trips_through_the_filesystem() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.read_pending("spcx-usd").unwrap(), None);

        store.write_pending("spcx-usd", &pending(5)).unwrap();
        assert_eq!(store.read_pending("spcx-usd").unwrap(), Some(pending(5)));
        // Every field needed to rebuild the transaction survives.
        let back = store.read_pending("spcx-usd").unwrap().unwrap();
        assert_eq!(back.wots_sig_hex.len(), 849 * 2);
        assert_eq!(back.mldsa_sig_hex.len(), 3309 * 2);
        assert_eq!(back.payload_hex.len(), 181 * 2);
    }

    #[test]
    fn t3_writing_leaves_no_temporary_file_behind() {
        // A stray .tmp would be harmless, but its absence confirms the
        // write-then-rename actually renamed.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.write_pending("sol-usd", &pending(1)).unwrap();
        let leftovers: Vec<_> = fs::read_dir(dir.path().join("pending"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec!["sol-usd.json".to_string()]);
    }

    #[test]
    fn t4_finalize_records_the_attestation_and_clears_the_record() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.write_pending("sol-usd", &pending(1)).unwrap();
        store.finalize("sol-usd", &attestation(1)).unwrap();

        assert_eq!(store.read_pending("sol-usd").unwrap(), None);
        let history = store.read_history("sol-usd", 10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].tx_signature, "tx-for-seq-1");
    }

    #[test]
    fn t5_finalize_is_idempotent() {
        // AlreadyLanded finalises a record whose transaction confirmed before a
        // restart, and a retry of that path must not fail on the missing file.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.finalize("sol-usd", &attestation(1)).unwrap();
        store.finalize("sol-usd", &attestation(2)).unwrap();
        assert_eq!(store.read_history("sol-usd", 10).unwrap().len(), 2);
    }

    #[test]
    fn t6_history_is_newest_first_and_limited() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        for seq in 1..=5 {
            store.append_history("sol-usd", &attestation(seq)).unwrap();
        }
        let recent = store.read_history("sol-usd", 2).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].seq, 5, "newest first");
        assert_eq!(recent[1].seq, 4);
        assert_eq!(store.read_history("sol-usd", 100).unwrap().len(), 5);
        assert!(store
            .read_history("never-published", 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn t7_a_corrupt_pending_record_is_an_error_not_a_fresh_start() {
        // Treating it as Fresh would sign a new price at a position that may
        // already have a signature in flight -- the one unrecoverable mistake.
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        fs::write(dir.path().join("pending/sol-usd.json"), b"{ truncated").unwrap();
        let err = store.read_pending("sol-usd").unwrap_err();
        assert!(matches!(err, Error::Corrupt { .. }), "{err}");
    }

    #[test]
    fn t8_one_bad_history_line_does_not_hide_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.append_history("sol-usd", &attestation(1)).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(dir.path().join("history/sol-usd.jsonl"))
            .unwrap()
            .write_all(b"not json\n")
            .unwrap();
        store.append_history("sol-usd", &attestation(2)).unwrap();
        let history = store.read_history("sol-usd", 10).unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].seq, 2);
    }
}
