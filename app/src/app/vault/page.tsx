'use client';

/**
 * The migration vault.
 *
 * Two ways to spend the same lamports. The Ed25519 hot key — the wallet in this
 * browser — can move a capped number of USD per day, priced by the oracle. The
 * recovery phrase can move everything, with a Winternitz one-time signature the
 * program verifies on chain, and can shut the Ed25519 path down for good.
 *
 * Everything the phrase does happens here: `pq-wasm` derives the keys and signs
 * in the page, the wallet only pays the fee. `scripts/verify-vault.mts` drives
 * the same functions this page calls and simulates every one of them against
 * the program on devnet.
 */

import Link from 'next/link';
import { useCallback, useEffect, useMemo, useState } from 'react';

import { Footer } from '@/components/Footer';
import { Headline, Snowfield } from '@/components/Atmosphere';
import { Nav } from '@/components/Nav';
import { api, type FeedEntry } from '@/lib/api';
import { explorerAddress, explorerTx, getAccount, readFeed } from '@/lib/chain';
import { short } from '@/lib/hex';
import { loadPq, type PqWasm } from '@/lib/pq';
import {
  addressToHex,
  decodeVault,
  hotKeyEnabled,
  latestBlockhash,
  programId,
  remainingUsdE6,
  sendAndConfirm,
  SYSTEM_PROGRAM,
  type Vault,
} from '@/lib/program';
import { formatSol, formatUsdE6, parseSol, parseUsd } from '@/lib/money';
import {
  deriveVault,
  prepareDeposit,
  prepareLockdown,
  prepareOpenVault,
  prepareWithdrawEd25519,
  prepareWithdrawPq,
  signPqAction,
  type Prepared,
} from '@/lib/vaultFlow';
import {
  forgetVault,
  listVaults,
  openSeed,
  saveVault,
  sealSeed,
  type StoredVault,
} from '@/lib/vaultStore';
import {
  connectWallet,
  injectedWallet,
  reconnectWallet,
  signTransaction,
} from '@/lib/wallet';

/**
 * Measured on devnet; see `docs/measurements.md`.
 *
 * Two CU figures, because they answer different questions: `withdrawPqCu` is
 * what the program itself consumes verifying the signature, and
 * `withdrawPqTxCu` is the whole transaction, 150 CU more for the ComputeBudget
 * instruction. A sentence about what the program checks wants the first; a
 * button describing the transaction it is about to send wants the second.
 *
 * All three `withdrawPq` figures come from a real submission made by this page.
 * `lockdownBytes` is still the CLI's, since no browser has sent one.
 */
const MEASURED = {
  withdrawPqCu: '38,404',
  withdrawPqTxCu: '38,554',
  withdrawPqBytes: '1,158',
  lockdownBytes: '1,149',
};

const MAX_STALENESS_SECS = 180;

type Chain = { vault: Vault; lamports: bigint; feedPublishTs: bigint; feedPrice: bigint; feedExpo: number };

function Panel({
  title,
  children,
  tone = 'plain',
}: {
  title?: string;
  children: React.ReactNode;
  tone?: 'plain' | 'warn';
}) {
  return (
    <section
      className="card"
      style={{
        padding: 24,
        display: 'flex',
        flexDirection: 'column',
        gap: 14,
        borderColor: tone === 'warn' ? 'rgba(255,107,74,0.35)' : 'var(--line)',
      }}
    >
      {title ? (
        <h2 className="display" style={{ margin: 0, fontSize: 20 }}>
          {title}
        </h2>
      ) : null}
      {children}
    </section>
  );
}

function Stat({ k, v, hint }: { k: string; v: string; hint?: string }) {
  return (
    <div
      style={{
        padding: '12px 14px',
        borderRadius: 0,
        background: 'rgba(7,8,13,0.6)',
        display: 'flex',
        flexDirection: 'column',
        minWidth: 0,
      }}
    >
      <span style={{ fontSize: 12, color: 'var(--dim)' }}>{k}</span>
      <span className="mono tabnum" style={{ fontSize: 15, overflowWrap: 'anywhere' }}>
        {v}
      </span>
      {hint ? <span style={{ fontSize: 12, color: 'var(--dim)' }}>{hint}</span> : null}
    </div>
  );
}

const buttonStyle = (kind: 'primary' | 'ghost' | 'danger'): React.CSSProperties => ({
  minHeight: 48,
  padding: '0 20px',
  borderRadius: 0,
  fontWeight: kind === 'primary' ? 700 : 500,
  cursor: 'pointer',
  background: kind === 'primary' ? 'var(--cyan)' : 'transparent',
  color:
    kind === 'primary'
      ? 'var(--ink-on-cyan)'
      : kind === 'danger'
        ? 'var(--warn)'
        : 'var(--cyan)',
  border:
    kind === 'primary'
      ? 'none'
      : `1px solid ${kind === 'danger' ? 'var(--warn)' : 'var(--line-strong)'}`,
});

const inputStyle: React.CSSProperties = {
  minHeight: 48,
  padding: '0 14px',
  borderRadius: 0,
  border: '1px solid var(--line)',
  background: 'rgba(7,8,13,0.7)',
  fontSize: 15,
  minWidth: 0,
};

const message = (err: unknown): string =>
  err instanceof Error ? err.message : String(err);

export default function VaultPage() {
  const [pq, setPq] = useState<PqWasm | null>(null);
  const [wallet, setWallet] = useState<string | null>(null);
  const [hasWallet, setHasWallet] = useState(false);
  const [feeds, setFeeds] = useState<FeedEntry[]>([]);
  const [stored, setStored] = useState<StoredVault[]>([]);
  const [active, setActive] = useState<StoredVault | null>(null);
  const [chain, setChain] = useState<Chain | null>(null);
  const [seed, setSeed] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ text: string; signature?: string } | null>(null);

  // Create flow.
  const [creating, setCreating] = useState(false);
  const [phrase, setPhrase] = useState<string | null>(null);
  const [written, setWritten] = useState(false);
  const [password, setPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [limitUsd, setLimitUsd] = useState('100');
  const [feedChoice, setFeedChoice] = useState('');

  // Recover: the 24 words plus the policy, which is all the address needs.
  const [recovering, setRecovering] = useState(false);
  const [recoverPhrase, setRecoverPhrase] = useState('');
  const [recoverOwner, setRecoverOwner] = useState('');

  // Unlock and actions.
  const [unlockPassword, setUnlockPassword] = useState('');
  const [typedPhrase, setTypedPhrase] = useState('');
  const [depositSol, setDepositSol] = useState('');
  const [hotSol, setHotSol] = useState('');
  const [pqSol, setPqSol] = useState('');
  const [pqDestination, setPqDestination] = useState('');

  useEffect(() => {
    setHasWallet(injectedWallet() !== null);
    setStored(listVaults());
    void reconnectWallet().then((address) => {
      if (address) setWallet(address);
    });
    void loadPq().then(setPq).catch((err) => setError(message(err)));
    void api
      .feeds()
      .then(({ feeds: list }) => {
        setFeeds(list);
        setFeedChoice((current) => current || (list[0]?.address ?? ''));
      })
      .catch((err) => setError(message(err)));
    // The scanner links here with the SOL it found, so the deposit box is
    // already filled with the number the user was just looking at.
    const prefill = new URLSearchParams(window.location.search).get('prefill');
    if (prefill) setDepositSol(prefill.replace(/,/g, ''));
  }, []);

  useEffect(() => {
    setStored(listVaults());
  }, [creating]);

  const refresh = useCallback(async (address: string) => {
    const account = await getAccount(address);
    if (!account) {
      setChain(null);
      throw new Error(`No vault account at ${address} yet.`);
    }
    const vault = decodeVault(account.data);
    const feed = await readFeed(vault.feed);
    setChain({
      vault,
      lamports: BigInt(account.lamports),
      feedPublishTs: feed?.publishTs ?? 0n,
      feedPrice: feed?.price ?? 0n,
      feedExpo: feed?.expo ?? 0,
    });
    return vault;
  }, []);

  useEffect(() => {
    if (!active) {
      setChain(null);
      return;
    }
    setSeed(null);
    void refresh(active.address).catch((err) => setError(message(err)));
  }, [active, refresh]);

  /** One place where a transaction is signed, sent and reported. */
  const submit = useCallback(
    async (label: string, prepare: () => Promise<Prepared>) => {
      setError(null);
      setNotice(null);
      setBusy(label);
      try {
        const { transaction, size } = await prepare();
        const signed = await signTransaction(transaction);
        const { signature } = await sendAndConfirm(
          signed.serialize({ requireAllSignatures: false, verifySignatures: false }),
        );
        setNotice({ text: `${label} confirmed, ${size} bytes on the wire.`, signature });
        if (active) await refresh(active.address);
        return signature;
      } catch (err) {
        setError(message(err));
        return null;
      } finally {
        setBusy(null);
      }
    },
    [active, refresh],
  );

  const feedLabel = useMemo(
    () => feeds.find((f) => f.address === chain?.vault.feed)?.label ?? 'unknown feed',
    [feeds, chain],
  );

  const ageSecs = chain
    ? Math.floor(Date.now() / 1000) - Number(chain.feedPublishTs)
    : 0;
  const feedFresh = chain !== null && chain.feedPublishTs > 0n && ageSecs <= MAX_STALENESS_SECS;

  /** What the hot path would charge, by the program's own arithmetic. */
  const hotCost = useMemo(() => {
    if (!pq || !chain || !hotSol.trim()) return null;
    try {
      const lamports = parseSol(hotSol);
      if (lamports === 0n) return null;
      return BigInt(
        pq.usd_e6_for_lamports(
          lamports.toString(),
          chain.feedPrice.toString(),
          chain.feedExpo,
        ),
      );
    } catch {
      return null;
    }
  }, [pq, chain, hotSol]);

  const remaining = chain
    ? remainingUsdE6(chain.vault, Math.floor(Date.now() / 1000))
    : 0n;

  // Integer percentage of today's allowance already spent, for the limit bar.
  // Derived from `remaining` rather than `spentUsdE6` so the day rollover is
  // already applied: a stale `spentUsdE6` would draw yesterday's bar.
  const usedPct =
    chain && chain.vault.dailyLimitUsdE6 > 0n
      ? Number(
          ((chain.vault.dailyLimitUsdE6 - remaining) * 100n) /
            chain.vault.dailyLimitUsdE6,
        )
      : 0;

  // ---------------------------------------------------------------- create
  const create = async () => {
    if (!pq || !wallet || !phrase) return;
    setError(null);
    setBusy('Opening the vault');
    try {
      if (password.length < 8) throw new Error('Use a password of at least 8 characters.');
      if (password !== confirm) throw new Error('The two passwords do not match.');
      if (!feedChoice) throw new Error('Choose a feed to price the daily cap.');
      const dailyLimitUsdE6 = parseUsd(limitUsd);
      if (dailyLimitUsdE6 === 0n) {
        throw new Error('A hybrid vault needs a non-zero daily cap; the program refuses zero.');
      }
      const seedHex = pq.recovery_phrase_to_seed(phrase);
      const policy = {
        label: '',
        feed: feedChoice,
        owner: wallet,
        dailyLimitUsdE6,
      };
      const { address, key0 } = await deriveVault(pq, seedHex, policy);
      const sealed = await sealSeed(seedHex, password);
      const entry: StoredVault = {
        version: 1,
        address,
        label: policy.label,
        feed: policy.feed,
        feedLabel: feeds.find((f) => f.address === policy.feed)?.label ?? '',
        owner: wallet,
        dailyLimitUsdE6: dailyLimitUsdE6.toString(),
        createdAt: Date.now(),
        ...sealed,
      };

      const blockhash = await latestBlockhash();
      const { transaction, size } = await prepareOpenVault(
        programId(),
        address,
        key0,
        policy,
        wallet,
        blockhash,
      );
      const signedTx = await signTransaction(transaction);
      const { signature } = await sendAndConfirm(
        signedTx.serialize({ requireAllSignatures: false, verifySignatures: false }),
      );

      // Stored only after the vault exists, so the list never shows a vault
      // that was never opened.
      const savedLocally = saveVault(entry);
      setStored(listVaults());
      setActive(entry);
      setSeed(seedHex);
      setCreating(false);
      setPhrase(null);
      setWritten(false);
      setPassword('');
      setConfirm('');
      setNotice({
        text: savedLocally
          ? `Vault opened, ${size} bytes on the wire. The encrypted phrase is in this browser.`
          : `Vault opened, ${size} bytes. This browser refused to store anything, so the 24 words are your only copy.`,
        signature,
      });
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(null);
    }
  };

  // --------------------------------------------------------------- recover
  /**
   * Find a vault again from its words.
   *
   * The policy is inside the address, so recovery needs the feed, the cap and
   * the hot owner as well as the phrase — and getting any of them wrong derives
   * a different address that does not exist, which is a clear failure rather
   * than a wrong vault.
   */
  const recover = async () => {
    if (!pq || !wallet) return;
    setError(null);
    setBusy('Looking for the vault');
    try {
      if (password.length < 8) throw new Error('Use a password of at least 8 characters.');
      if (password !== confirm) throw new Error('The two passwords do not match.');
      const seedHex = pq.recovery_phrase_to_seed(
        recoverPhrase.trim().replace(/\s+/g, ' '),
      );
      const owner = recoverOwner.trim() || wallet;
      const dailyLimitUsdE6 = parseUsd(limitUsd);
      const policy = { label: '', feed: feedChoice, owner, dailyLimitUsdE6 };
      const { address } = await deriveVault(pq, seedHex, policy);
      const account = await getAccount(address);
      if (!account) {
        throw new Error(
          `No vault exists at ${address}, which is where those words and this ` +
            `policy point. Check the feed, the daily limit and the hot owner — ` +
            `all three are part of the address.`,
        );
      }
      const onChain = decodeVault(account.data);
      const entry: StoredVault = {
        version: 1,
        address,
        label: policy.label,
        feed: policy.feed,
        feedLabel: feeds.find((f) => f.address === policy.feed)?.label ?? '',
        owner,
        dailyLimitUsdE6: dailyLimitUsdE6.toString(),
        createdAt: Date.now(),
        ...(await sealSeed(seedHex, password)),
      };
      saveVault(entry);
      setStored(listVaults());
      setActive(entry);
      setSeed(seedHex);
      setRecovering(false);
      setRecoverPhrase('');
      setPassword('');
      setConfirm('');
      setNotice({
        text: `Recovered ${address}, at key position ${onChain.seq} and holding ${formatSol(BigInt(account.lamports))} SOL.`,
      });
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(null);
    }
  };

  // ---------------------------------------------------------------- unlock
  const unlock = async () => {
    if (!active) return;
    setError(null);
    setBusy('Unlocking');
    try {
      setSeed(await openSeed(active, unlockPassword));
      setUnlockPassword('');
      setNotice({ text: 'Recovery phrase unlocked for this page only.' });
    } catch (err) {
      setError(message(err));
    } finally {
      setBusy(null);
    }
  };

  const unlockByPhrase = async () => {
    if (!pq || !active) return;
    setError(null);
    try {
      const seedHex = pq.recovery_phrase_to_seed(typedPhrase.trim().replace(/\s+/g, ' '));
      setSeed(seedHex);
      setTypedPhrase('');
      setNotice({ text: 'Recovery phrase accepted for this page only.' });
    } catch (err) {
      setError(
        `That phrase was rejected by its own checksum, so a word is wrong. ${message(err)}`,
      );
    }
  };

  // ---------------------------------------------------------------- actions
  const pqAction = async (
    kind: 'withdraw' | 'lockdown',
    lamports = 0n,
    destination = '',
  ) => {
    if (!pq || !wallet || !active || !chain || !seed) return;
    await submit(kind === 'withdraw' ? 'Quantum-safe withdrawal' : 'Lockdown', async () => {
      const vaultHex = await addressToHex(active.address);
      const programHex = await addressToHex(programId());
      const signed = signPqAction(
        pq,
        seed,
        pq.vault_domain(active.label),
        programHex,
        vaultHex,
        chain.vault,
        kind === 'withdraw'
          ? {
              kind: 'withdraw',
              lamports,
              destinationHex: await addressToHex(destination),
            }
          : { kind: 'lockdown' },
      );
      const blockhash = await latestBlockhash();
      return kind === 'withdraw'
        ? prepareWithdrawPq(
            programId(),
            active.address,
            destination,
            lamports,
            chain.vault,
            signed,
            wallet,
            blockhash,
          )
        : prepareLockdown(
            programId(),
            active.address,
            chain.vault,
            signed,
            wallet,
            blockhash,
          );
    });
  };

  return (
    <>
      <Nav current="/vault" />

      <Snowfield
        count={70}
        fallTo={420}
        style={{
          padding: '56px 24px 44px',
          display: 'flex',
          flexDirection: 'column',
          alignItems: 'center',
          gap: 18,
          textAlign: 'center',
        }}
      >
        <Headline
          lead="Your wallet spends a little."
          plain="your quantum key"
          accent="holds the rest"
          size="clamp(25px, 5vw, 56px)"
        />
        <p
          style={{
            position: 'relative',
            margin: 0,
            width: '100%',
            maxWidth: 660,
            fontSize: 14,
            color: 'var(--muted)',
          }}
        >
          A Permafrost vault spends two ways. Your wallet moves up to a daily
          USD limit, priced by the <Link href="/oracle">signed oracle</Link>. A
          24-word recovery phrase moves everything, with a hash-based signature
          the program checks in {MEASURED.withdrawPqCu} compute units — and can
          switch the wallet off permanently.
        </p>
      </Snowfield>

      <section
        className="wrap"
        style={{
          paddingTop: 8,
          paddingBottom: 48,
          display: 'flex',
          flexDirection: 'column',
          gap: 20,
          maxWidth: 1000,
        }}
      >

        {error ? (
          <div
            className="card"
            role="alert"
            style={{
              padding: 18,
              borderColor: 'rgba(255,107,74,0.45)',
              color: 'var(--warn-soft)',
            }}
          >
            {error}
          </div>
        ) : null}
        {notice ? (
          <div
            className="card"
            style={{ padding: 18, borderColor: 'var(--line-strong)' }}
            aria-live="polite"
          >
            {notice.text}{' '}
            {notice.signature ? (
              <a href={explorerTx(notice.signature)} target="_blank" rel="noreferrer">
                View the transaction
              </a>
            ) : null}
          </div>
        ) : null}

        {!wallet ? (
          <Panel title="Connect the wallet that will hold the hot key">
            <p style={{ margin: 0, color: 'var(--muted)' }}>
              This wallet becomes the capped Ed25519 owner and pays the fees.
              Every Solana transaction needs an Ed25519 fee payer — that part is
              not quantum-safe and this project does not pretend otherwise. What
              is protected is the <em>authorisation</em>: the signed message
              binds the amount, the destination and the next key.
            </p>
            {hasWallet ? (
              <button
                type="button"
                style={{ ...buttonStyle('primary'), alignSelf: 'flex-start' }}
                onClick={() => {
                  void connectWallet()
                    .then(setWallet)
                    .catch((err) => setError(message(err)));
                }}
              >
                Connect wallet
              </button>
            ) : (
              <p style={{ margin: 0, color: 'var(--warn-soft)' }}>
                No Solana wallet is installed in this browser. The vault needs
                one to pay fees, even for the quantum-safe path.
              </p>
            )}
            <div
              className="brk"
              style={{
                padding: '14px 16px',
                border: '1px solid rgba(11,228,228,0.35)',
                fontSize: 13,
                color: 'var(--ink-2)',
              }}
            >
              <b style={{ color: 'var(--cyan)', fontWeight: 600 }}>
                Switch your wallet to Devnet first.
              </b>{' '}
              The program, the feeds and your vault all live there. A wallet
              left on mainnet still signs correctly — the app submits to devnet
              itself rather than letting the wallet send — but the approval will
              be labelled mainnet and may warn that the transaction will fail.
              Free devnet SOL:{' '}
              <a href="https://faucet.solana.com" target="_blank" rel="noreferrer">
                faucet.solana.com
              </a>
              .
            </div>
          </Panel>
        ) : null}

        {wallet ? (
          <Panel>
            <div
              style={{
                display: 'flex',
                flexWrap: 'wrap',
                gap: 12,
                alignItems: 'center',
                justifyContent: 'space-between',
              }}
            >
              <span style={{ color: 'var(--muted)' }}>
                Wallet{' '}
                <a
                  className="mono"
                  href={explorerAddress(wallet)}
                  target="_blank"
                  rel="noreferrer"
                >
                  {short(wallet, 6, 6)}
                </a>
                {stored.length > 0 ? ` · ${stored.length} vault${stored.length === 1 ? '' : 's'} known here` : ''}
              </span>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                {stored.map((entry) => (
                  <button
                    key={entry.address}
                    type="button"
                    onClick={() => setActive(entry)}
                    className="mono"
                    style={{
                      ...buttonStyle(active?.address === entry.address ? 'primary' : 'ghost'),
                      minHeight: 44,
                      fontSize: 14,
                    }}
                  >
                    {short(entry.address, 4, 4)}
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => {
                    setCreating((c) => !c);
                    setRecovering(false);
                    setActive(null);
                  }}
                  style={{ ...buttonStyle('ghost'), minHeight: 44 }}
                >
                  {creating ? 'Cancel' : 'Create a vault'}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setRecovering((r) => !r);
                    setCreating(false);
                    setActive(null);
                  }}
                  style={{ ...buttonStyle('ghost'), minHeight: 44 }}
                >
                  {recovering ? 'Cancel' : 'Recover with 24 words'}
                </button>
              </div>
            </div>
          </Panel>
        ) : null}

        {creating && wallet ? (
          <Panel title="Create a vault">
            <div
              style={{
                display: 'grid',
                gap: 12,
                gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))',
              }}
            >
              <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                  Feed that prices the cap
                </span>
                <select
                  value={feedChoice}
                  onChange={(e) => setFeedChoice(e.target.value)}
                  style={{ ...inputStyle, background: 'var(--panel-solid)' }}
                >
                  {feeds.map((feed) => (
                    <option key={feed.address} value={feed.address}>
                      {feed.label}
                    </option>
                  ))}
                </select>
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                  Daily limit for the wallet, USD
                </span>
                <input
                  value={limitUsd}
                  onChange={(e) => setLimitUsd(e.target.value)}
                  inputMode="decimal"
                  className="mono"
                  style={inputStyle}
                />
              </label>
            </div>
            <p style={{ margin: 0, fontSize: 14, color: 'var(--dim)' }}>
              Both choices are hashed into the vault&rsquo;s address, so nobody
              can take that address with a feed they control or a different cap.
              Neither can be changed afterwards.
            </p>

            {!phrase ? (
              <button
                type="button"
                style={{ ...buttonStyle('primary'), alignSelf: 'flex-start' }}
                disabled={!pq}
                onClick={() => {
                  if (!pq) return;
                  try {
                    setPhrase(pq.generate_recovery_phrase());
                  } catch (err) {
                    setError(message(err));
                  }
                }}
              >
                Generate the recovery phrase
              </button>
            ) : (
              <>
                <div
                  style={{
                    padding: 16,
                    borderRadius: 0,
                    background: 'rgba(7,8,13,0.75)',
                    border: '1px solid var(--line-strong)',
                    display: 'grid',
                    gap: 8,
                    gridTemplateColumns: 'repeat(auto-fit, minmax(120px, 1fr))',
                  }}
                >
                  {phrase.split(' ').map((word, at) => (
                    <span key={`${at}-${word}`} className="mono" style={{ fontSize: 14 }}>
                      <span style={{ color: 'var(--dim)' }}>{at + 1}. </span>
                      {word}
                    </span>
                  ))}
                </div>
                <p style={{ margin: 0, color: 'var(--warn-soft)' }}>
                  These 24 words <b>are</b> the vault. Write them down now. The
                  copy this browser keeps is encrypted with your password and
                  disappears if you clear site data — the words are the only
                  backup, and nobody can reissue them.
                </p>
                <label style={{ display: 'flex', gap: 10, alignItems: 'center' }}>
                  <input
                    type="checkbox"
                    checked={written}
                    onChange={(e) => setWritten(e.target.checked)}
                    style={{ width: 20, height: 20 }}
                  />
                  I have written down all 24 words, in order.
                </label>
                <div
                  style={{
                    display: 'grid',
                    gap: 12,
                    gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))',
                  }}
                >
                  <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                    <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                      Password for the copy in this browser
                    </span>
                    <input
                      type="password"
                      value={password}
                      onChange={(e) => setPassword(e.target.value)}
                      autoComplete="new-password"
                      style={inputStyle}
                    />
                  </label>
                  <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                    <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                      Again
                    </span>
                    <input
                      type="password"
                      value={confirm}
                      onChange={(e) => setConfirm(e.target.value)}
                      autoComplete="new-password"
                      style={inputStyle}
                    />
                  </label>
                </div>
                <button
                  type="button"
                  style={{ ...buttonStyle('primary'), alignSelf: 'flex-start' }}
                  disabled={!written || busy !== null || !pq}
                  onClick={() => void create()}
                >
                  {busy === 'Opening the vault' ? 'Opening…' : 'Open the vault'}
                </button>
              </>
            )}
          </Panel>
        ) : null}

        {recovering && wallet ? (
          <Panel title="Recover a vault from its 24 words">
            <p style={{ margin: 0, color: 'var(--muted)' }}>
              The words alone are not enough to find the vault, because the
              policy is hashed into its address. Give the same feed, daily limit
              and hot owner it was opened with — getting one wrong derives an
              address that does not exist, which fails clearly rather than
              finding somebody else&rsquo;s vault.
            </p>
            <textarea
              value={recoverPhrase}
              onChange={(e) => setRecoverPhrase(e.target.value)}
              rows={3}
              spellCheck={false}
              placeholder="All 24 words, in order"
              className="mono"
              style={{ ...inputStyle, minHeight: 90, padding: 12, resize: 'vertical' }}
            />
            <div
              style={{
                display: 'grid',
                gap: 12,
                gridTemplateColumns: 'repeat(auto-fit, minmax(200px, 1fr))',
              }}
            >
              <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 14, color: 'var(--muted)' }}>Feed</span>
                <select
                  value={feedChoice}
                  onChange={(e) => setFeedChoice(e.target.value)}
                  style={{ ...inputStyle, background: 'var(--panel-solid)' }}
                >
                  {feeds.map((feed) => (
                    <option key={feed.address} value={feed.address}>
                      {feed.label}
                    </option>
                  ))}
                </select>
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                  Daily limit, USD
                </span>
                <input
                  value={limitUsd}
                  onChange={(e) => setLimitUsd(e.target.value)}
                  inputMode="decimal"
                  className="mono"
                  style={inputStyle}
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                  Hot owner (blank = this wallet)
                </span>
                <input
                  value={recoverOwner}
                  onChange={(e) => setRecoverOwner(e.target.value)}
                  placeholder={short(wallet, 6, 6)}
                  spellCheck={false}
                  className="mono"
                  style={inputStyle}
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                  New password for this browser
                </span>
                <input
                  type="password"
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  autoComplete="new-password"
                  style={inputStyle}
                />
              </label>
              <label style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 14, color: 'var(--muted)' }}>Again</span>
                <input
                  type="password"
                  value={confirm}
                  onChange={(e) => setConfirm(e.target.value)}
                  autoComplete="new-password"
                  style={inputStyle}
                />
              </label>
            </div>
            <button
              type="button"
              style={{ ...buttonStyle('primary'), alignSelf: 'flex-start' }}
              disabled={busy !== null || !pq || recoverPhrase.trim().length === 0}
              onClick={() => void recover()}
            >
              {busy === 'Looking for the vault' ? 'Looking…' : 'Find the vault'}
            </button>
          </Panel>
        ) : null}

        {active && chain ? (
          <>
            <Panel title={`Vault ${short(active.address, 5, 5)}`}>
              <div
                style={{
                  display: 'grid',
                  gap: 10,
                  gridTemplateColumns: 'repeat(auto-fit, minmax(170px, 1fr))',
                }}
              >
                <Stat k="Balance" v={`${formatSol(chain.lamports)} SOL`} />
                <Stat
                  k="Mode"
                  v={chain.vault.mode === 'Hybrid' ? 'Hybrid' : 'PQ-only'}
                  hint={
                    chain.vault.mode === 'Hybrid'
                      ? 'wallet capped, phrase unlimited'
                      : 'the wallet can no longer spend'
                  }
                />
                <Stat
                  k="Quantum key position"
                  v={`seq ${chain.vault.seq}`}
                  hint={`key ${chain.vault.currentKey.slice(0, 10)}…`}
                />
                <Stat k="Daily limit" v={formatUsdE6(chain.vault.dailyLimitUsdE6)} />
                <Stat
                  k="Remaining today"
                  v={formatUsdE6(remaining)}
                  hint={`spent ${formatUsdE6(chain.vault.spentUsdE6)}`}
                />
                <Stat
                  k="Pricing feed"
                  v={feedLabel}
                  hint={feedFresh ? `fresh, ${ageSecs}s old` : `stale, ${ageSecs}s old`}
                />
              </div>

              {chain.vault.mode === 'Hybrid' ? (
                <div
                  style={{ display: 'flex', flexDirection: 'column', gap: 8 }}
                >
                  <div
                    style={{
                      display: 'flex',
                      justifyContent: 'space-between',
                      gap: 8,
                      fontSize: 13,
                    }}
                  >
                    <span style={{ color: 'var(--muted)' }}>
                      wallet key today
                    </span>
                    <span style={{ color: 'var(--ink-2)' }}>
                      {formatUsdE6(chain.vault.dailyLimitUsdE6 - remaining)} of{' '}
                      {formatUsdE6(chain.vault.dailyLimitUsdE6)} used
                    </span>
                  </div>
                  <div
                    role="img"
                    aria-label={`${formatUsdE6(remaining)} of ${formatUsdE6(chain.vault.dailyLimitUsdE6)} still spendable by the wallet today`}
                    style={{ height: 8, background: 'rgba(11,228,228,0.1)' }}
                  >
                    <div
                      style={{
                        height: '100%',
                        width: `${usedPct}%`,
                        background: 'var(--cyan)',
                        boxShadow: '0 0 12px rgba(11,228,228,0.6)',
                        animation:
                          'fill 1.3s cubic-bezier(.2,.8,.2,1) .2s both',
                      }}
                    />
                  </div>
                </div>
              ) : (
                /* Lockdown is one-way, so the vault card ices over for good. */
                <div
                  style={{
                    position: 'relative',
                    overflow: 'hidden',
                    padding: '16px 18px',
                    border: '1px solid rgba(234,246,255,0.4)',
                    background:
                      'linear-gradient(155deg, rgba(234,246,255,0.16), rgba(11,228,228,0.05) 45%, rgba(234,246,255,0.11))',
                    backdropFilter: 'blur(2px)',
                    animation: 'frost 1.1s ease-out both',
                    fontSize: 14,
                  }}
                >
                  <svg
                    width="140"
                    height="140"
                    viewBox="0 0 140 140"
                    aria-hidden="true"
                    style={{ position: 'absolute', top: -8, left: -8 }}
                  >
                    <g
                      stroke="rgba(234,246,255,0.75)"
                      strokeWidth="1.4"
                      fill="none"
                      strokeLinecap="round"
                    >
                      <path d="M10 10l60 60M10 10l70 18M10 10l18 70M40 40l14-22M40 40l-22 14M62 62l16-8M62 62l-8 16" />
                    </g>
                  </svg>
                  <span style={{ position: 'relative' }}>
                    The wallet key is frozen. This vault is post-quantum only —
                    the recovery phrase is the one way left to move anything,
                    and it still works.
                  </span>
                </div>
              )}
              <span style={{ fontSize: 13, color: 'var(--dim)' }}>
                <a href={explorerAddress(active.address)} target="_blank" rel="noreferrer">
                  {active.address}
                </a>
                {' · '}
                <button
                  type="button"
                  onClick={() => {
                    forgetVault(active.address);
                    setStored(listVaults());
                    setActive(null);
                  }}
                  style={{
                    background: 'none',
                    border: 'none',
                    color: 'var(--dim)',
                    textDecoration: 'underline',
                    cursor: 'pointer',
                    padding: 0,
                    font: 'inherit',
                  }}
                >
                  forget it in this browser
                </button>
              </span>
            </Panel>

            <Panel title="Deposit">
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                <input
                  value={depositSol}
                  onChange={(e) => setDepositSol(e.target.value)}
                  placeholder="SOL"
                  inputMode="decimal"
                  className="mono"
                  style={{ ...inputStyle, flex: '1 1 200px' }}
                />
                <button
                  type="button"
                  style={buttonStyle('primary')}
                  disabled={busy !== null || !wallet}
                  onClick={() => {
                    if (!wallet) return;
                    void (async () => {
                      try {
                        const lamports = parseSol(depositSol);
                        if (lamports === 0n) throw new Error('Enter an amount above zero.');
                        const blockhash = await latestBlockhash();
                        await submit('Deposit', () =>
                          prepareDeposit(
                            programId(),
                            active.address,
                            lamports,
                            wallet,
                            blockhash,
                          ),
                        );
                      } catch (err) {
                        setError(message(err));
                      }
                    })();
                  }}
                >
                  {busy === 'Deposit' ? 'Depositing…' : 'Deposit'}
                </button>
              </div>
            </Panel>

            <Panel title="Spend with the wallet">
              {!hotKeyEnabled(chain.vault) ? (
                <p style={{ margin: 0, color: 'var(--warn-soft)' }}>
                  This vault is PQ-only. The Ed25519 path is permanently closed
                  — there is no instruction that reopens it, because someone who
                  had broken that key must not be able to.
                </p>
              ) : (
                <>
                  <p style={{ margin: 0, color: 'var(--muted)' }}>
                    Goes to the owner and nowhere else: the program requires the
                    destination to be {short(chain.vault.ownerEd25519, 4, 4)}, so
                    a stolen key cannot sweep elsewhere.
                  </p>
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                    <input
                      value={hotSol}
                      onChange={(e) => setHotSol(e.target.value)}
                      placeholder="SOL"
                      inputMode="decimal"
                      className="mono"
                      style={{ ...inputStyle, flex: '1 1 200px' }}
                    />
                    <button
                      type="button"
                      style={buttonStyle('primary')}
                      disabled={
                        busy !== null ||
                        !feedFresh ||
                        wallet !== chain.vault.ownerEd25519 ||
                        (hotCost !== null && hotCost > remaining)
                      }
                      onClick={() => {
                        if (!wallet) return;
                        void (async () => {
                          try {
                            const lamports = parseSol(hotSol);
                            if (lamports === 0n) throw new Error('Enter an amount above zero.');
                            const blockhash = await latestBlockhash();
                            await submit('Wallet withdrawal', () =>
                              prepareWithdrawEd25519(
                                programId(),
                                chain.vault,
                                active.address,
                                lamports,
                                wallet,
                                blockhash,
                              ),
                            );
                          } catch (err) {
                            setError(message(err));
                          }
                        })();
                      }}
                    >
                      {busy === 'Wallet withdrawal' ? 'Withdrawing…' : 'Withdraw'}
                    </button>
                  </div>
                  <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                    {hotCost !== null
                      ? `That spends ${formatUsdE6(hotCost)} of ${formatUsdE6(remaining)} left today, at the oracle's price. The program charges the same figure, rounded up.`
                      : `${formatUsdE6(remaining)} left today.`}
                  </span>
                  {!feedFresh ? (
                    <span style={{ fontSize: 14, color: 'var(--warn-soft)' }}>
                      The feed is {ageSecs}s old and the program refuses anything
                      over {MAX_STALENESS_SECS}s. A cap is only as good as the
                      price behind it, so this path closes when the oracle stops
                      — the phrase below still works, by design.
                    </span>
                  ) : null}
                  {wallet !== chain.vault.ownerEd25519 ? (
                    <span style={{ fontSize: 14, color: 'var(--warn-soft)' }}>
                      This vault&rsquo;s hot key is{' '}
                      {short(chain.vault.ownerEd25519, 4, 4)}, not the connected
                      wallet.
                    </span>
                  ) : null}
                </>
              )}
            </Panel>

            <Panel title="Spend with the recovery phrase" tone="warn">
              {!seed ? (
                <>
                  <p style={{ margin: 0, color: 'var(--muted)' }}>
                    The phrase signs here, in this page, and is never sent
                    anywhere. Unlock the encrypted copy, or type the 24 words.
                  </p>
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                    <input
                      type="password"
                      value={unlockPassword}
                      onChange={(e) => setUnlockPassword(e.target.value)}
                      placeholder="Password"
                      autoComplete="current-password"
                      style={{ ...inputStyle, flex: '1 1 200px' }}
                    />
                    <button
                      type="button"
                      style={buttonStyle('ghost')}
                      disabled={busy !== null || unlockPassword.length === 0}
                      onClick={() => void unlock()}
                    >
                      {busy === 'Unlocking' ? 'Unlocking…' : 'Unlock'}
                    </button>
                  </div>
                  <details>
                    <summary style={{ cursor: 'pointer', color: 'var(--muted)' }}>
                      Or type the 24 words
                    </summary>
                    <div style={{ display: 'flex', flexDirection: 'column', gap: 10, paddingTop: 10 }}>
                      <textarea
                        value={typedPhrase}
                        onChange={(e) => setTypedPhrase(e.target.value)}
                        rows={3}
                        spellCheck={false}
                        className="mono"
                        style={{ ...inputStyle, minHeight: 90, padding: 12, resize: 'vertical' }}
                      />
                      <button
                        type="button"
                        style={{ ...buttonStyle('ghost'), alignSelf: 'flex-start' }}
                        disabled={!pq || typedPhrase.trim().length === 0}
                        onClick={() => void unlockByPhrase()}
                      >
                        Use this phrase
                      </button>
                      <span style={{ fontSize: 13, color: 'var(--dim)' }}>
                        A mistyped word fails the phrase&rsquo;s own checksum and
                        is refused, rather than deriving a different vault that
                        would look empty.
                      </span>
                    </div>
                  </details>
                </>
              ) : (
                <>
                  <p style={{ margin: 0, color: 'var(--muted)' }}>
                    Unlocked. This signature uses key position{' '}
                    <b>{chain.vault.seq.toString()}</b> and rotates the vault to{' '}
                    {(chain.vault.seq + 1n).toString()} — a Winternitz key signs
                    once, so the page checks the derived key against the chain
                    before signing anything.
                  </p>
                  <div
                    style={{
                      display: 'grid',
                      gap: 10,
                      gridTemplateColumns: 'repeat(auto-fit, minmax(200px, 1fr))',
                    }}
                  >
                    <input
                      value={pqSol}
                      onChange={(e) => setPqSol(e.target.value)}
                      placeholder="SOL"
                      inputMode="decimal"
                      className="mono"
                      style={inputStyle}
                    />
                    <input
                      value={pqDestination}
                      onChange={(e) => setPqDestination(e.target.value)}
                      placeholder="Destination address"
                      spellCheck={false}
                      className="mono"
                      style={inputStyle}
                    />
                  </div>
                  <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                    <button
                      type="button"
                      style={buttonStyle('primary')}
                      disabled={busy !== null || !pqSol.trim() || !pqDestination.trim()}
                      onClick={() => {
                        void (async () => {
                          try {
                            const lamports = parseSol(pqSol);
                            if (lamports === 0n) throw new Error('Enter an amount above zero.');
                            await pqAction('withdraw', lamports, pqDestination.trim());
                          } catch (err) {
                            setError(message(err));
                          }
                        })();
                      }}
                    >
                      {busy === 'Quantum-safe withdrawal'
                        ? 'Signing…'
                        : `Withdraw (${MEASURED.withdrawPqBytes} B, ${MEASURED.withdrawPqTxCu} CU)`}
                    </button>
                    <button
                      type="button"
                      style={buttonStyle('ghost')}
                      onClick={() => {
                        setPqDestination(wallet ?? '');
                        setPqSol(formatSol(chain.lamports > 2_000_000n ? chain.lamports - 2_000_000n : 0n));
                      }}
                    >
                      Sweep to my wallet
                    </button>
                  </div>
                  <span style={{ fontSize: 13, color: 'var(--dim)' }}>
                    The amount, the destination and the next key are all inside
                    the signature. A relayer that swaps the destination produces
                    a digest the signature does not cover, and the program
                    rejects it — there is no separate equality check because
                    there does not need to be.
                  </span>

                  {chain.vault.mode === 'Hybrid' ? (
                    <div
                      style={{
                        marginTop: 6,
                        paddingTop: 14,
                        borderTop: '1px solid var(--line)',
                        display: 'flex',
                        flexDirection: 'column',
                        gap: 10,
                      }}
                    >
                      <b style={{ fontWeight: 600 }}>Close the Ed25519 path for good</b>
                      <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                        One-way. After this the wallet cannot move these
                        lamports at any amount, and only the phrase can. There
                        is no instruction back, because an attacker holding the
                        broken key must not be able to undo it.
                      </span>
                      <button
                        type="button"
                        style={{ ...buttonStyle('danger'), alignSelf: 'flex-start' }}
                        disabled={busy !== null}
                        onClick={() => {
                          if (
                            !window.confirm(
                              'Lock this vault to the recovery phrase permanently? The wallet will never be able to spend from it again.',
                            )
                          ) {
                            return;
                          }
                          void pqAction('lockdown');
                        }}
                      >
                        {busy === 'Lockdown'
                          ? 'Locking…'
                          : `Lock down (${MEASURED.lockdownBytes} B)`}
                      </button>
                    </div>
                  ) : null}
                </>
              )}
            </Panel>
          </>
        ) : null}

        {wallet && !active && !creating ? (
          <Panel>
            <p style={{ margin: 0, color: 'var(--muted)' }}>
              {stored.length > 0
                ? 'Pick a vault above, or create another.'
                : 'No vault in this browser yet. Create one, or recover an existing one from its 24 words.'}
            </p>
          </Panel>
        ) : null}
      </section>
      <Footer left="Vault and oracle on Solana devnet" />
    </>
  );
}

