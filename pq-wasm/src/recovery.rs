//! Recovery phrases: 24 words in, a WOTS seed out.
//!
//! The phrase is a standard BIP-39 English mnemonic, used for its wordlist and
//! its checksum — so a mistyped word is caught rather than silently deriving a
//! different, empty vault. The *seed* is not BIP-39's: it is
//! [`pq_core::seed_from_recovery_entropy`], Keccak over the raw entropy, which
//! keeps the project to one hash family and means the phrase is not a working
//! wallet seed. See `docs/decisions.md` D19.

use bip39::{Language, Mnemonic};
use pq_core::{seed_from_recovery_entropy, RECOVERY_ENTROPY_LEN, SEED_LEN};

/// Words in a generated phrase. 24 words is 256 bits of entropy.
pub const PHRASE_WORDS: usize = 24;

#[derive(Debug)]
pub enum Error {
    /// The platform CSPRNG failed. Never fall back to anything weaker.
    Entropy,
    Phrase(&'static str),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            // The browser's crypto.getRandomValues does not fail in practice.
            // If it ever does, generating a key from a guessable seed would be
            // worse than refusing, so this is an error and not a fallback.
            Error::Entropy => write!(f, "no secure randomness available; refusing to continue"),
            Error::Phrase(m) => write!(f, "recovery phrase: {m}"),
        }
    }
}

/// A fresh phrase from platform randomness.
pub fn generate() -> Result<String, Error> {
    let mut entropy = [0u8; RECOVERY_ENTROPY_LEN];
    getrandom::fill(&mut entropy).map_err(|_| Error::Entropy)?;
    let phrase = Mnemonic::from_entropy(&entropy)
        .map_err(|_| Error::Phrase("could not encode entropy"))?
        .to_string();
    // Zeroing is best-effort here: `Mnemonic` and the returned `String` still
    // hold the secret, and in a browser neither can be wiped reliably.
    entropy.fill(0);
    Ok(phrase)
}

/// Validate a phrase and derive its seed.
///
/// Whitespace and case are normalised first, because a phrase that was written
/// on paper gets typed back with stray spacing.
pub fn to_seed(phrase: &str) -> Result<[u8; SEED_LEN], Error> {
    let normalised = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
    let lowered = normalised.to_lowercase();
    let words = lowered.split(' ').count();
    if words != PHRASE_WORDS {
        return Err(Error::Phrase(match words {
            0..=23 => "too few words; expected 24",
            _ => "too many words; expected 24",
        }));
    }
    let mnemonic = Mnemonic::parse_in_normalized(Language::English, &lowered).map_err(|_| {
        // Covers both an unknown word and a valid-looking phrase whose
        // checksum fails, which is what catches a single mistyped word.
        Error::Phrase("not a valid BIP-39 English phrase (check for a mistyped word)")
    })?;
    let (entropy, len) = mnemonic.to_entropy_array();
    if len != RECOVERY_ENTROPY_LEN {
        return Err(Error::Phrase("phrase does not carry 256 bits of entropy"));
    }
    let mut fixed = [0u8; RECOVERY_ENTROPY_LEN];
    fixed.copy_from_slice(&entropy[..RECOVERY_ENTROPY_LEN]);
    let seed = seed_from_recovery_entropy(&fixed);
    fixed.fill(0);
    Ok(seed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A known-good 24-word phrase; its entropy is all zeros.
    const ZEROS: &str = "abandon abandon abandon abandon abandon abandon abandon abandon \
                         abandon abandon abandon abandon abandon abandon abandon abandon \
                         abandon abandon abandon abandon abandon abandon abandon art";

    #[test]
    fn r1_a_generated_phrase_round_trips() {
        let phrase = generate().unwrap();
        assert_eq!(phrase.split(' ').count(), PHRASE_WORDS);
        assert_eq!(to_seed(&phrase).unwrap(), to_seed(&phrase).unwrap());
    }

    #[test]
    fn r2_two_phrases_differ() {
        // Weak, but it catches the failure that matters: a stubbed or
        // all-zero RNG, which would hand every user the same vault key.
        let a = generate().unwrap();
        let b = generate().unwrap();
        assert_ne!(a, b);
        assert_ne!(to_seed(&a).unwrap(), to_seed(&b).unwrap());
    }

    #[test]
    fn r3_the_seed_is_keccak_over_the_entropy_not_bip39s() {
        let seed = to_seed(ZEROS).unwrap();
        assert_eq!(seed, seed_from_recovery_entropy(&[0u8; 32]));
        // BIP-39's own seed for this phrase starts 5eb00bbd..., and must not
        // be what we derive: the phrase is not a wallet seed.
        assert_ne!(hex::encode(seed)[..8].to_string(), "5eb00bbd");
    }

    #[test]
    fn r4_spacing_and_case_are_forgiving() {
        let seed = to_seed(ZEROS).unwrap();
        let messy = format!("  {}  ", ZEROS.to_uppercase().replace(' ', "   "));
        assert_eq!(to_seed(&messy).unwrap(), seed);
    }

    #[test]
    fn r5_a_mistyped_word_is_rejected_not_silently_accepted() {
        // Deriving a different seed from a typo would show an empty vault and
        // look like lost funds, so the checksum has to catch it.
        let typo = ZEROS.replace("art", "arm");
        assert!(matches!(to_seed(&typo), Err(Error::Phrase(_))), "checksum");
        let unknown = ZEROS.replace("art", "zzzz");
        assert!(matches!(to_seed(&unknown), Err(Error::Phrase(_))));
    }

    #[test]
    fn r6_wrong_length_is_named_clearly() {
        assert!(to_seed("abandon abandon art").is_err());
        assert!(to_seed("").is_err());
        let long = format!("{ZEROS} art");
        assert!(to_seed(&long).is_err());
    }
}
