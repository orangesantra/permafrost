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
import { IceCore, Snowfield } from '@/components/Atmosphere';
import { CyclingTagline, type Tagline } from '@/components/CyclingTagline';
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
/** One per product: the threat, the proof, and the protection. */
const TAGLINES: Tagline[] = [
  { lead: 'A quantum computer needs', plain: 'nothing but', accent: 'your address' },
  { lead: 'Prices signed with a key', plain: 'quantum computers', accent: 'can\u2019t forge' },
  { lead: 'Quantum computers break', plain: 'one of your keys.', accent: 'Not both.' },
];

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
    ok: { bg: 'rgba(11,228,228,0.1)', fg: 'var(--cyan-soft)' },
    warn: { bg: 'rgba(255,107,74,0.14)', fg: 'var(--warn-soft)' },
    mute: { bg: 'rgba(159,182,204,0.1)', fg: 'var(--muted)' },
  }[tone];
  return (
    <span
      title={title}
      style={{
        display: 'inline-block',
        padding: '3px 9px',
        borderRadius: 0,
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
  divided,
}: {
  n: number;
  title: string;
  children: React.ReactNode;
  divided?: boolean;
}) {
  return (
    <li
      style={{
        display: 'flex',
        flexDirection: 'column',
        gap: 10,
        padding: 28,
        listStyle: 'none',
        borderLeft: divided ? '1px solid var(--line)' : undefined,
      }}
    >
      <span style={{ fontSize: 13, color: 'var(--cyan)' }}>
        {String(n).padStart(2, '0')}
      </span>
      <b
        className="display"
        style={{ fontSize: 26, fontWeight: 500, letterSpacing: '-1px' }}
      >
        {title}
      </b>
      <span style={{ fontSize: 14, color: 'var(--ink-2)' }}>{children}</span>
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

  // Holdings only the /onchain endpoints can price: the long tail, and the
  // reason this scanner exists rather than reusing a listed-market feed.
  const longTail = rows.filter((r) => r.pricedBy === 'coingecko_onchain').length;

  // The five largest priced holdings, as flex ratios for the value bar. Shares
  // come from micro-dollars, so nothing is rounded through a float on the way.
  const split = useMemo(() => {
    const valued = rows
      .filter((r) => r.micros !== undefined && r.micros > 0n)
      .sort((a, b) => (b.micros! > a.micros! ? 1 : b.micros! < a.micros! ? -1 : 0))
      .slice(0, 5);
    const sum = valued.reduce((at, r) => at + r.micros!, 0n);
    if (sum === 0n) return [];
    const tint = [0.32, 0.22, 0.15, 0.1, 0.06];
    return valued.map((r, i) => ({
      key: r.key,
      symbol: r.symbol,
      value: formatUsd(r.micros!),
      pct: Number((r.micros! * 1000n) / sum) / 10,
      tint: tint[i] ?? 0.06,
    }));
  }, [rows]);
  const remaining = scan ? scan.holdings.length - scan.attempted : 0;

  return (
    <>
      <Nav current="/" />
      <Snowfield
        count={110}
        fallTo={940}
        style={{
          minHeight: 840,
          padding: '64px 24px 110px',
          display: 'flex',
          flexDirection: 'column',
          alignItems: 'center',
        }}
      >
        <IceCore />
        <div style={{ marginTop: -54, width: '100%' }}>
          <CyclingTagline items={TAGLINES} />
        </div>
        <p
          style={{
            position: 'relative',
            zIndex: 1,
            margin: '18px 0 0',
            width: '100%',
            maxWidth: 470,
            textAlign: 'center',
            fontSize: 14,
            color: 'var(--muted)',
          }}
        >
          Scan a wallet, verify a signed price, and move what matters behind a
          key with nothing to break.
        </p>

        <form
          onSubmit={(event) => {
            event.preventDefault();
            void run(input.trim());
          }}
          style={{
            position: 'relative',
            zIndex: 1,
            marginTop: 56,
            width: 690,
            maxWidth: '100%',
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
          }}
        >
          <label htmlFor="address" style={{ paddingLeft: 16, fontSize: 16 }}>
            Wallet Address
          </label>
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: '12px 19px' }}>
            <input
              id="address"
              className="mono"
              value={input}
              onChange={(event) => setInput(event.target.value)}
              placeholder="paste your wallet address"
              spellCheck={false}
              autoComplete="off"
              style={{
                flex: '1 1 360px',
                minWidth: 0,
                height: 48,
                padding: '0 16px',
                border: '1px solid var(--cyan)',
                background: 'rgba(12,14,21,0.6)',
                fontSize: 15,
              }}
            />
            <button
              type="submit"
              className="btn"
              disabled={busy || input.trim().length === 0}
              style={{
                flex: '0 0 152px',
                height: 48,
                fontSize: 16,
                fontWeight: 500,
                cursor: busy ? 'progress' : 'pointer',
                opacity: busy || input.trim().length === 0 ? 0.55 : 1,
              }}
            >
              {busy ? 'scanning\u2026' : 'scan wallet'}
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
                  background: 'transparent',
                  border: '1px solid var(--cyan)',
                  color: 'var(--cyan)',
                  cursor: 'pointer',
                }}
              >
                use my wallet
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
                background: 'transparent',
                border: '1px solid var(--line)',
                color: 'var(--muted)',
                cursor: 'pointer',
              }}
            >
              try an example wallet
            </button>
            <span style={{ fontSize: 13, color: 'var(--muted)' }}>
              Read-only. Nothing is signed, and no key leaves your browser.
            </span>
          </div>
        </form>
      </Snowfield>

      <section
        className="wrap"
        style={{
          paddingTop: 8,
          paddingBottom: 48,
          display: 'flex',
          flexDirection: 'column',
          gap: 28,
        }}
      >

        {error ? (
          <div
            className="card"
            style={{
              padding: 18,
              borderColor: 'rgba(255,107,74,0.4)',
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
                style={{
                  display: 'flex',
                  flexWrap: 'wrap',
                  justifyContent: 'space-between',
                  alignItems: 'flex-end',
                  gap: '12px 24px',
                  paddingBottom: 20,
                  borderBottom: '1px solid var(--line)',
                  animation: 'settle 0.4s ease-out',
                }}
              >
                <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                  <span style={{ fontSize: 13, color: 'var(--muted)' }}>
                    scan result for{' '}
                    <a
                      href={explorerAddress(scan.address)}
                      target="_blank"
                      rel="noreferrer"
                      className="mono"
                    >
                      {short(scan.address, 4, 4)}
                    </a>
                  </span>
                  <h2
                    className="display"
                    style={{
                      margin: 0,
                      fontSize: 'clamp(28px, 4vw, 40px)',
                      lineHeight: 1.15,
                      letterSpacing: '-1.5px',
                      color: 'var(--ink-2)',
                    }}
                  >
                    {rows.length} token{rows.length === 1 ? '' : 's'} found.{' '}
                    <span style={{ color: 'var(--ink)' }}>
                      {total > 0n
                        ? 'Every one is exposed.'
                        : 'Nothing has a price yet.'}
                    </span>
                  </h2>
                </div>
                <span style={{ fontSize: 12, color: 'var(--muted)' }}>
                  {scan.upstreamCalls} upstream request
                  {scan.upstreamCalls === 1 ? '' : 's'} spent
                </span>
              </div>

              <div
                style={{
                  display: 'grid',
                  gridTemplateColumns: 'repeat(auto-fit, minmax(260px, 1fr))',
                  gap: 16,
                }}
              >
                <div
                  className="brk"
                  style={{
                    padding: '26px 28px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                    border: '1px solid rgba(255,107,74,0.28)',
                  }}
                >
                  <span style={{ fontSize: 13, color: 'var(--muted)' }}>
                    exposed to quantum attack
                  </span>
                  <span
                    className="display tabnum"
                    style={{
                      fontSize: 48,
                      lineHeight: 1.1,
                      letterSpacing: '-2px',
                      color: 'var(--warn)',
                    }}
                  >
                    {formatUsd(total)}
                  </span>
                  <span style={{ fontSize: 12, color: 'var(--muted)' }}>
                    secured only by your Ed25519 key
                  </span>
                </div>
                <div
                  style={{
                    padding: '26px 28px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                    border: '1px solid var(--line)',
                  }}
                >
                  <span style={{ fontSize: 13, color: 'var(--muted)' }}>
                    priced by CoinGecko
                  </span>
                  <span
                    className="display tabnum"
                    style={{ fontSize: 48, lineHeight: 1.1, letterSpacing: '-2px' }}
                  >
                    {priced} of {rows.length}
                  </span>
                  <span style={{ fontSize: 12, color: 'var(--muted)' }}>
                    holdings with a live price
                  </span>
                </div>
                <div
                  style={{
                    padding: '26px 28px',
                    display: 'flex',
                    flexDirection: 'column',
                    gap: 6,
                    border: '1px solid var(--line)',
                  }}
                >
                  <span style={{ fontSize: 13, color: 'var(--muted)' }}>
                    long tail
                  </span>
                  <span
                    className="display tabnum"
                    style={{
                      fontSize: 48,
                      lineHeight: 1.1,
                      letterSpacing: '-2px',
                      color: 'var(--cyan)',
                    }}
                  >
                    {longTail}
                  </span>
                  <span style={{ fontSize: 12, color: 'var(--muted)' }}>
                    priced only by the on-chain API
                  </span>
                </div>
              </div>

              {split.length > 0 ? (
                <div
                  role="img"
                  aria-label={`Value split: ${split
                    .map((s) => `${s.symbol} ${s.pct.toFixed(0)} percent`)
                    .join(', ')}`}
                  style={{
                    display: 'flex',
                    height: 52,
                    border: '1px solid rgba(11,228,228,0.3)',
                    fontSize: 13,
                  }}
                >
                  {split.map((slice, at) => (
                    <div
                      key={slice.key}
                      style={{
                        flex: `${slice.pct} 1 0`,
                        background: `rgba(11,228,228,${slice.tint})`,
                        borderLeft: at > 0 ? '1px solid var(--bg)' : undefined,
                        display: 'flex',
                        alignItems: 'center',
                        gap: 10,
                        padding: '0 12px',
                        minWidth: 0,
                        overflow: 'hidden',
                        whiteSpace: 'nowrap',
                      }}
                    >
                      {slice.symbol}
                      <span style={{ color: 'var(--cyan-soft)' }}>
                        {slice.value}
                      </span>
                    </div>
                  ))}
                </div>
              ) : null}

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
                      borderRadius: 0,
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

        <ol
          style={{
            listStyle: 'none',
            margin: 0,
            padding: 0,
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fit, minmax(260px, 1fr))',
            border: '1px solid var(--line)',
          }}
        >
          <Step n={1} title="Shor’s algorithm recovers the private key">
            Ed25519 security rests on the discrete logarithm problem. A
            large-enough quantum computer solves it, and on Solana the public
            key it needs is the address itself — already published by every
            transaction you have ever sent.
          </Step>
          <Step
            n={2}
            title="A vault whose spending authority is hash-based"
            divided
          >
            Permafrost vaults accept Winternitz one-time signatures, verified on
            chain in 38,404 compute units. Hash-based
            signatures have no discrete logarithm to solve. The Ed25519 key
            stays usable for small daily amounts, capped in USD by the oracle.
          </Step>
          <Step
            n={3}
            title="Priced by an oracle that signs what it publishes"
            divided
          >
            The USD cap needs a price, and a price is only as good as its
            signature. Each update carries a Winternitz signature checked by the
            program and an ML-DSA-65 attestation anyone can verify
            independently.
          </Step>
        </ol>
      </section>

      <section
        style={{
          borderTop: '1px solid var(--line)',
          borderBottom: '1px solid var(--line)',
        }}
      >
        <div
          className="wrap"
          style={{
            padding: '72px 24px',
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'center',
            gap: 24,
            textAlign: 'center',
          }}
        >
          <h2
            className="display"
            style={{
              margin: 0,
              maxWidth: 820,
              fontSize: 'clamp(32px, 4.4vw, 48px)',
              lineHeight: 1.15,
              letterSpacing: '-2px',
              color: 'var(--ink-2)',
              textWrap: 'balance',
            }}
          >
            {scan ? `Move ${solAmount} SOL ` : 'Move your SOL '}
            <span style={{ color: 'var(--ink)' }}>
              behind a key a quantum computer can&rsquo;t break
            </span>
          </h2>
          <p
            style={{
              margin: 0,
              maxWidth: 560,
              fontSize: 14,
              color: 'var(--muted)',
            }}
          >
            Your wallet keeps working up to a daily dollar limit, priced by the
            quantum-safe oracle. The 24-word recovery phrase controls everything
            else. The vault holds SOL; tokens stay where they are for now.
          </p>
          <div
            style={{
              display: 'flex',
              flexWrap: 'wrap',
              justifyContent: 'center',
              gap: 16,
            }}
          >
            <Link
              href={`/vault?prefill=${encodeURIComponent(solAmount)}`}
              className="btn"
              style={{
                display: 'flex',
                alignItems: 'center',
                height: 48,
                padding: '0 26px',
                textDecoration: 'none',
                fontSize: 16,
              }}
            >
              migrate to vault
            </Link>
            <Link
              href="/oracle"
              style={{
                display: 'flex',
                alignItems: 'center',
                height: 48,
                padding: '0 26px',
                border: '1px solid var(--cyan)',
                color: 'var(--cyan)',
                textDecoration: 'none',
                fontSize: 16,
              }}
            >
              see the oracle
            </Link>
          </div>
        </div>
      </section>
      <Footer left="Balances from mainnet, prices from the CoinGecko API, oracle and vault on devnet" />
    </>
  );
}
