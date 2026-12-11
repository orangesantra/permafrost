'use client';

/**
 * The Quantum Exposure Scanner.
 *
 * Balances come from a validator, straight to the browser. Prices come from the
 * publisher's `/scan`, which holds the CoinGecko key — so this page can show a
 * long-tail price without a secret in its bundle, and the arithmetic in between
 * is integer-only (`lib/money.ts`), because a 1e-14 price times a 1e15 balance
 * is exactly where floating point stops telling the truth.
 */

import Link from 'next/link';
import { useCallback, useEffect, useMemo, useState } from 'react';

import { Footer } from '@/components/Footer';
import { Nav } from '@/components/Nav';
import { api, type ScanAsset } from '@/lib/api';
import {
  explorerAddress,
  getBalance,
  getTokenHoldings,
  isAddress,
  LAMPORTS_PER_SOL,
  type Holding,
} from '@/lib/chain';
import { SCAN_RPC_IS_PROXIED } from '@/lib/env';
import {
  buildRows,
  MINTS_PER_SCAN,
  pricedCount,
  SOL_ID,
  totalMicros,
  type ExposureRow,
} from '@/lib/exposure';
import { short } from '@/lib/hex';
import { formatAmount, formatSol, formatUsd } from '@/lib/money';
import { connectWallet, injectedWallet, reconnectWallet } from '@/lib/wallet';

/**
 * A public mainnet address holding several of the tokens this oracle prices.
 * Here so the page demonstrates itself without a wallet; nothing is sent to it.
 */
const EXAMPLE_ADDRESS = 'EPzqisGz8Q9s1tLrgTXp8QZfdQSGwxLLFS998mr8d4v5';

type Scan = {
  address: string;
  lamports: bigint;
  holdings: Holding[];
  /** Mints whose decimals could not be read, so whose balance cannot be shown. */
  unreadable: string[];
  /** What the API answered, keyed by mint (or by `solana` for the native row). */
  priced: Record<string, ScanAsset>;
  /** Holdings sent for pricing so far. The API caps one request at 60 mints. */
  attempted: number;
  upstreamCalls: number;
};


function Chip({
  tone,
  children,
  title,
}: {
  tone: 'ok' | 'warn' | 'mute';
  children: React.ReactNode;
  title?: string;
}) {
  const colour = {
    ok: { bg: 'rgba(125,240,255,0.1)', fg: 'var(--cyan-soft)' },
    warn: { bg: 'rgba(255,138,92,0.14)', fg: 'var(--warn-soft)' },
    mute: { bg: 'rgba(159,182,204,0.1)', fg: 'var(--muted)' },
  }[tone];
  return (
    <span
      title={title}
      style={{
        display: 'inline-block',
        padding: '3px 9px',
        borderRadius: 999,
        background: colour.bg,
        color: colour.fg,
        fontSize: 12,
        fontWeight: 600,
        whiteSpace: 'nowrap',
      }}
    >
      {children}
    </span>
  );
}

function Step({
  n,
  title,
  children,
}: {
  n: number;
  title: string;
  children: React.ReactNode;
}) {
  return (
    <li
      style={{
        display: 'flex',
        gap: 14,
        alignItems: 'flex-start',
        listStyle: 'none',
      }}
    >
      <span
        className="display"
        style={{
          flex: 'none',
          width: 34,
          height: 34,
          borderRadius: 10,
          display: 'grid',
          placeItems: 'center',
          background: 'rgba(125,240,255,0.12)',
          border: '1px solid var(--line)',
          color: 'var(--cyan)',
          fontSize: 15,
        }}
      >
        {n}
      </span>
      <div>
        <b style={{ fontWeight: 600 }}>{title}</b>
        <p style={{ margin: '2px 0 0', color: 'var(--muted)', fontSize: 15 }}>
          {children}
        </p>
      </div>
    </li>
  );
}

const cell: React.CSSProperties = {
  padding: '12px 14px',
  borderBottom: '1px solid var(--line)',
  textAlign: 'left',
  verticalAlign: 'top',
};

const head: React.CSSProperties = {
  ...cell,
  fontSize: 12,
  letterSpacing: '0.04em',
  textTransform: 'uppercase',
  color: 'var(--dim)',
  fontWeight: 600,
  whiteSpace: 'nowrap',
};

/**
 * The sentence to show for a failure.
 *
 * Each of these is a different thing for the operator to do, and the raw
 * message says none of them: a 503 means the publisher has no mainnet endpoint
 * configured, a 429 means it has one and is rate-limiting, and a 403 means a
 * directly-configured endpoint refused us.
 */
function explain(err: unknown): string {
  const message = err instanceof Error ? err.message : String(err);
  if (SCAN_RPC_IS_PROXIED) {
    if (/503|not enabled/i.test(message)) {
      return `The publisher is not proxying mainnet reads (${message}). Set SCAN_RPC_URL in the publisher's environment — not NEXT_PUBLIC_SCAN_RPC_URL, which would publish the key to every visitor.`;
    }
    if (/429|busy/i.test(message)) {
      return `The publisher's RPC proxy is rate-limiting (${message}). It refuses rather than queues, so the price loop never waits behind a scan. Retry in a moment.`;
    }
    if (/502|bad gateway/i.test(message)) {
      return `The publisher reached its mainnet endpoint and got an error back (${message}). If it is still on the shared public endpoint, that one answers a handful of requests and then refuses.`;
    }
  }
  if (/403|forbidden/i.test(message)) {
    return `The mainnet RPC refused the request (${message}). The shared public endpoint answers a handful and then rate-limits; configure SCAN_RPC_URL on the publisher to use your own.`;
  }
  return message;
}

export default function ScannerPage() {
  const [input, setInput] = useState('');
  const [scan, setScan] = useState<Scan | null>(null);
  const [busy, setBusy] = useState(false);
  const [pricingMore, setPricingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [hasWallet, setHasWallet] = useState(false);

  useEffect(() => {
    setHasWallet(injectedWallet() !== null);
    // An already-approved wallet fills the field; one that has not approved this
    // site is not read, and that is the normal case rather than a failure.
    void reconnectWallet().then((address) => {
      if (address) setInput((current) => current || address);
    });
  }, []);

  const run = useCallback(async (address: string) => {
    setError(null);
    setBusy(true);
    setScan(null);
    try {
      if (!isAddress(address)) {
        throw new Error(`${address} is not a 32-byte Solana address.`);
      }
      const [lamports, { holdings, unreadable }] = await Promise.all([
        getBalance(address),
        getTokenHoldings(address),
      ]);
      const first = holdings.slice(0, MINTS_PER_SCAN);
      const response = await api.scan(
        first.map((h) => h.mint),
        lamports > 0n ? [SOL_ID] : [],
      );
      const priced: Record<string, ScanAsset> = {};
      for (const asset of response.assets) priced[asset.mint] = asset;
      setScan({
        address,
        lamports,
        holdings,
        unreadable,
        priced,
        attempted: first.length,
        upstreamCalls: response.upstream_calls,
      });
    } catch (err) {
      setError(explain(err));
    } finally {
      setBusy(false);
    }
  }, []);

  /** Price the next batch. Each one costs the shared upstream budget, so it is a
   *  deliberate click rather than something this page does on its own. */
  const priceMore = useCallback(async () => {
    if (!scan) return;
    setPricingMore(true);
    setError(null);
    try {
      const next = scan.holdings.slice(
        scan.attempted,
        scan.attempted + MINTS_PER_SCAN,
      );
      const response = await api.scan(
        next.map((h) => h.mint),
        [],
      );
      setScan((current) =>
        current === null
          ? current
          : {
              ...current,
              priced: {
                ...current.priced,
                ...Object.fromEntries(
                  response.assets.map((asset) => [asset.mint, asset]),
                ),
              },
              attempted: current.attempted + next.length,
              upstreamCalls: current.upstreamCalls + response.upstream_calls,
            },
      );
    } catch (err) {
      setError(explain(err));
    } finally {
      setPricingMore(false);
    }
  }, [scan]);

  const rows: ExposureRow[] = useMemo(
    () => (scan === null ? [] : buildRows(scan)),
    [scan],
  );

  const total = totalMicros(rows);
  const priced = pricedCount(rows);
  const solAmount = scan ? formatSol(scan.lamports) : '0';
  const remaining = scan ? scan.holdings.length - scan.attempted : 0;

  return (
    <>
      <Nav current="/" />
      <section
        className="wrap"
        style={{
          paddingTop: 28,
          paddingBottom: 48,
          display: 'flex',
          flexDirection: 'column',
          gap: 28,
        }}
      >
        <header
          style={{
            display: 'flex',
            flexDirection: 'column',
            gap: 16,
            maxWidth: 820,
          }}
        >
          <h1
            className="display"
            style={{
              margin: 0,
              fontSize: 'clamp(30px, 5vw, 46px)',
              lineHeight: 1.08,
              textWrap: 'balance',
            }}
          >
            Your Solana address is a public key. Quantum computers will read it.
          </h1>
          <p style={{ margin: 0, fontSize: 18, color: 'var(--muted)' }}>
            On Solana an address <em>is</em> an Ed25519 public key — the exact
            thing Shor&rsquo;s algorithm breaks. Everything below sits behind one.
            Prices for the long tail come from CoinGecko through this
            project&rsquo;s own quantum-safe oracle.
          </p>
        </header>

        <form
          className="card"
          onSubmit={(event) => {
            event.preventDefault();
            void run(input.trim());
          }}
          style={{
            padding: 20,
            display: 'flex',
            flexDirection: 'column',
            gap: 14,
          }}
        >
          <label
            htmlFor="address"
            style={{ fontSize: 14, color: 'var(--muted)' }}
          >
            A Solana mainnet address
          </label>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
            <input
              id="address"
              className="mono"
              value={input}
              onChange={(event) => setInput(event.target.value)}
              placeholder="Paste an address, or connect a wallet"
              spellCheck={false}
              autoComplete="off"
              style={{
                flex: '1 1 360px',
                minWidth: 0,
                minHeight: 48,
                padding: '0 16px',
                borderRadius: 14,
                border: '1px solid var(--line)',
                background: 'rgba(6,11,22,0.7)',
                fontSize: 15,
              }}
            />
            <button
              type="submit"
              disabled={busy || input.trim().length === 0}
              style={{
                minHeight: 48,
                padding: '0 24px',
                borderRadius: 14,
                border: 'none',
                background: 'var(--cyan)',
                color: 'var(--ink-on-cyan)',
                fontWeight: 700,
                cursor: busy ? 'progress' : 'pointer',
                opacity: busy || input.trim().length === 0 ? 0.55 : 1,
              }}
            >
              {busy ? 'Scanning…' : 'Scan'}
            </button>
          </div>
          <div
            style={{
              display: 'flex',
              flexWrap: 'wrap',
              gap: 10,
              alignItems: 'center',
            }}
          >
            {hasWallet ? (
              <button
                type="button"
                onClick={() => {
                  void connectWallet()
                    .then((address) => {
                      setInput(address);
                      return run(address);
                    })
                    .catch((err) => setError(explain(err)));
                }}
                style={{
                  minHeight: 44,
                  padding: '0 16px',
                  borderRadius: 12,
                  background: 'transparent',
                  border: '1px solid var(--line-strong)',
                  color: 'var(--cyan)',
                  cursor: 'pointer',
                }}
              >
                Use my wallet
              </button>
            ) : null}
            <button
              type="button"
              onClick={() => {
                setInput(EXAMPLE_ADDRESS);
                void run(EXAMPLE_ADDRESS);
              }}
              style={{
                minHeight: 44,
                padding: '0 16px',
                borderRadius: 12,
                background: 'transparent',
                border: '1px solid var(--line)',
                color: 'var(--muted)',
                cursor: 'pointer',
              }}
            >
              Try an example wallet
            </button>
            <span style={{ fontSize: 13, color: 'var(--dim)' }}>
              Read-only. Nothing is signed, and no key leaves your browser.
            </span>
          </div>
        </form>

        {error ? (
          <div
            className="card"
            style={{
              padding: 18,
              borderColor: 'rgba(255,138,92,0.4)',
              color: 'var(--warn-soft)',
            }}
            role="alert"
          >
            {error}
          </div>
        ) : null}

        <div aria-live="polite">
          {scan ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 20 }}>
              <div
                className="card"
                style={{
                  padding: 24,
                  display: 'flex',
                  flexWrap: 'wrap',
                  gap: 24,
                  alignItems: 'flex-end',
                  justifyContent: 'space-between',
                  animation: 'settle 0.4s ease-out',
                }}
              >
                <div>
                  <span style={{ fontSize: 13, color: 'var(--dim)' }}>
                    Exposed to one Ed25519 key
                  </span>
                  <div
                    className="display tabnum"
                    style={{
                      fontSize: 'clamp(32px, 6vw, 48px)',
                      lineHeight: 1.1,
                      color: total > 0n ? 'var(--warn)' : 'var(--ink)',
                    }}
                  >
                    {formatUsd(total)}
                  </div>
                  <span style={{ fontSize: 14, color: 'var(--muted)' }}>
                    {priced} of {rows.length} holdings priced ·{' '}
                    <a
                      href={explorerAddress(scan.address)}
                      target="_blank"
                      rel="noreferrer"
                      className="mono"
                    >
                      {short(scan.address, 6, 6)}
                    </a>
                  </span>
                </div>
                <div
                  style={{
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 8,
                    alignItems: 'flex-start',
                  }}
                >
                  <Link
                    href={`/vault?prefill=${encodeURIComponent(solAmount)}`}
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      minHeight: 48,
                      padding: '0 24px',
                      borderRadius: 14,
                      background: 'var(--cyan)',
                      color: 'var(--ink-on-cyan)',
                      textDecoration: 'none',
                      fontWeight: 700,
                    }}
                  >
                    Move {solAmount} SOL behind a PQ vault
                  </Link>
                  <span style={{ fontSize: 13, color: 'var(--dim)' }}>
                    The vault holds SOL. Tokens stay where they are for now.
                  </span>
                </div>
              </div>

              <div className="card" style={{ overflowX: 'auto' }}>
                <table
                  style={{
                    width: '100%',
                    minWidth: 720,
                    borderCollapse: 'collapse',
                    fontSize: 15,
                  }}
                >
                  <caption
                    style={{
                      captionSide: 'top',
                      padding: '16px 14px 4px',
                      textAlign: 'left',
                      color: 'var(--muted)',
                      fontSize: 14,
                    }}
                  >
                    Balances read from a mainnet validator. Prices from
                    CoinGecko, through this project&rsquo;s API —{' '}
                    {scan.upstreamCalls} upstream request
                    {scan.upstreamCalls === 1 ? '' : 's'} spent.
                  </caption>
                  <thead>
                    <tr>
                      <th style={head}>Token</th>
                      <th style={{ ...head, textAlign: 'right' }}>Balance</th>
                      <th style={{ ...head, textAlign: 'right' }}>Price</th>
                      <th style={{ ...head, textAlign: 'right' }}>Value</th>
                      <th style={head}>Priced by</th>
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((row) => (
                      <tr key={row.key}>
                        <td style={cell}>
                          <div
                            style={{
                              display: 'flex',
                              alignItems: 'center',
                              gap: 8,
                              flexWrap: 'wrap',
                            }}
                          >
                            <b style={{ fontWeight: 600 }}>{row.symbol}</b>
                            {row.token2022 ? (
                              <Chip
                                tone="mute"
                                title="Held under the Token-2022 program"
                              >
                                Token-2022
                              </Chip>
                            ) : null}
                            {row.accounts > 1 ? (
                              <Chip tone="mute">
                                {row.accounts} accounts
                              </Chip>
                            ) : null}
                          </div>
                          <span
                            className="mono"
                            style={{ fontSize: 12, color: 'var(--dim)' }}
                          >
                            {row.native ? 'native balance' : short(row.key, 6, 6)}
                          </span>
                        </td>
                        <td
                          className="mono tabnum"
                          style={{ ...cell, textAlign: 'right' }}
                        >
                          {formatAmount(row.amount, row.decimals)}
                        </td>
                        <td
                          className="mono tabnum"
                          style={{ ...cell, textAlign: 'right' }}
                          title={row.price ?? undefined}
                        >
                          {row.price ? `$${row.price}` : '—'}
                        </td>
                        <td
                          className="tabnum"
                          style={{
                            ...cell,
                            textAlign: 'right',
                            fontWeight: row.micros ? 600 : 400,
                          }}
                        >
                          {row.micros === undefined
                            ? '—'
                            : formatUsd(row.micros)}
                        </td>
                        <td style={cell}>
                          {row.pricedBy === 'coingecko_onchain' ? (
                            <Chip tone="ok">On-chain DEX</Chip>
                          ) : row.pricedBy === 'coingecko_simple' ? (
                            <Chip tone="ok">Listed market</Chip>
                          ) : row.pricedBy === 'not-attempted' ? (
                            <Chip tone="mute">Not priced yet</Chip>
                          ) : (
                            <Chip
                              tone="warn"
                              title="CoinGecko has no price for this mint. The holding is still exposed."
                            >
                              No price
                            </Chip>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>

              {remaining > 0 ? (
                <div
                  className="card"
                  style={{
                    padding: 18,
                    display: 'flex',
                    flexWrap: 'wrap',
                    gap: 14,
                    alignItems: 'center',
                    justifyContent: 'space-between',
                  }}
                >
                  <span style={{ color: 'var(--muted)' }}>
                    {remaining} more mint{remaining === 1 ? '' : 's'} held. The
                    API prices {MINTS_PER_SCAN} per request, and the order above
                    is by token count — not by value, which the browser cannot
                    know until something prices it.
                  </span>
                  <button
                    type="button"
                    onClick={() => void priceMore()}
                    disabled={pricingMore}
                    style={{
                      minHeight: 44,
                      padding: '0 18px',
                      borderRadius: 12,
                      background: 'transparent',
                      border: '1px solid var(--line-strong)',
                      color: 'var(--cyan)',
                      cursor: pricingMore ? 'progress' : 'pointer',
                    }}
                  >
                    {pricingMore
                      ? 'Pricing…'
                      : `Price ${Math.min(remaining, MINTS_PER_SCAN)} more`}
                  </button>
                </div>
              ) : null}

              {scan.unreadable.length > 0 ? (
                <div className="card" style={{ padding: 18 }}>
                  <b style={{ fontWeight: 600 }}>
                    {scan.unreadable.length} holding
                    {scan.unreadable.length === 1 ? '' : 's'} could not be scaled
                  </b>
                  <p style={{ margin: '4px 0 0', color: 'var(--muted)' }}>
                    Their mint accounts did not return a decimals byte, so the
                    raw integer would be off by orders of magnitude. Listed
                    rather than dropped, because an unreadable balance is still a
                    balance:{' '}
                    <span className="mono" style={{ fontSize: 13 }}>
                      {scan.unreadable.map((m) => short(m, 4, 4)).join(', ')}
                    </span>
                  </p>
                </div>
              ) : null}
            </div>
          ) : null}
        </div>

        <div
          className="card"
          style={{ padding: 24, display: 'flex', flexDirection: 'column', gap: 18 }}
        >
          <h2 className="display" style={{ margin: 0, fontSize: 22 }}>
            What Permafrost does about it
          </h2>
          <ol
            style={{
              margin: 0,
              padding: 0,
              display: 'flex',
              flexDirection: 'column',
              gap: 16,
            }}
          >
            <Step n={1} title="Shor’s algorithm recovers the private key">
              Ed25519 security rests on the discrete logarithm problem. A
              large-enough quantum computer solves it, and on Solana the public
              key it needs is the address itself — already published by every
              transaction you have ever sent.
            </Step>
            <Step n={2} title="A vault whose spending authority is hash-based">
              Permafrost vaults accept Winternitz one-time signatures, verified
              on chain in 37,818 compute units. Hash-based signatures have no
              discrete logarithm to solve. The Ed25519 key stays usable for small
              daily amounts, capped in USD by the oracle below.
            </Step>
            <Step n={3} title="Priced by an oracle that signs what it publishes">
              The USD cap needs a price, and a price is only as good as its
              signature. Each update carries a Winternitz signature checked by
              the program and an ML-DSA-65 attestation anyone can verify
              independently.
            </Step>
          </ol>
          <Link
            href="/oracle"
            style={{ alignSelf: 'flex-start', fontWeight: 600 }}
          >
            See a signed price verified in the browser →
          </Link>
        </div>
      </section>
      <Footer left="Balances from mainnet, prices from the CoinGecko API, oracle and vault on devnet" />
    </>
  );
}
