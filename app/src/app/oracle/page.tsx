'use client';

/**
 * Live feeds, and an attestation checked in front of you.
 *
 * The data split is the point of the page. Price, `seq` and `current_key` come
 * from the feed account over JSON-RPC — from a validator, not from us. Only the
 * ML-DSA attestation comes from the publisher's API, because 3,309 bytes of
 * signature and a 1,952-byte key cannot fit in a Solana transaction.
 */
import { useCallback, useEffect, useMemo, useState } from 'react';

import { Footer } from '@/components/Footer';
import { Nav } from '@/components/Nav';
import {
  api,
  type Attestation,
  type FeedEntry,
  type HistoryPoint,
  type Publisher,
} from '@/lib/api';
import {
  decodePayload,
  formatPrice,
  verifyAttestation,
  type Check,
  type Verification,
} from '@/lib/attestation';
import { explorerTx, readFeed, type Feed } from '@/lib/chain';
import { FALLBACK_FEEDS, FALLBACK_PUBLISHER_ID } from '@/lib/feedFallback';
import { hex, short, unhex } from '@/lib/hex';
import { loadPq, type PqWasm } from '@/lib/pq';

/** Measured on devnet; see docs/measurements.md. */
const MEASURED = {
  updateCu: '37,818',
  updateBytes: '1,185',
  wotsSigBytes: '849',
  mldsaSigBytes: '3,309',
};

type Loaded = {
  attestation: Attestation;
  history: HistoryPoint[];
  feed: Feed | null;
  /** The key that signed this update, from the previous attestation. */
  signingKey?: string;
  feedError?: string;
};

function Badge({
  ok,
  state,
  children,
}: {
  ok: boolean;
  state?: Check['state'];
  children: React.ReactNode;
}) {
  if (state === 'stale') {
    return (
      <span
        style={{
          display: 'inline-flex',
          alignItems: 'center',
          gap: 6,
          padding: '4px 10px',
          borderRadius: 999,
          background: 'rgba(255,255,255,0.06)',
          color: 'var(--muted)',
          fontSize: 13,
          fontWeight: 600,
        }}
      >
        <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
          <path
            d="M3.5 7h7"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
          />
        </svg>
        {children}
      </span>
    );
  }
  return <BadgeInner ok={ok}>{children}</BadgeInner>;
}

function BadgeInner({ ok, children }: { ok: boolean; children: React.ReactNode }) {
  return (
    <span
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 6,
        padding: '4px 10px',
        borderRadius: 999,
        background: ok ? 'rgba(125,240,255,0.1)' : 'rgba(255,138,92,0.14)',
        color: ok ? 'var(--cyan-soft)' : 'var(--warn-soft)',
        fontSize: 13,
        fontWeight: 600,
      }}
    >
      <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
        {ok ? (
          <path
            d="M3 7.5l2.5 2.5L11 4"
            fill="none"
            stroke="var(--cyan)"
            strokeWidth="2"
            strokeLinecap="round"
          />
        ) : (
          <path
            d="M4 4l6 6M10 4l-6 6"
            fill="none"
            stroke="var(--warn)"
            strokeWidth="2"
            strokeLinecap="round"
          />
        )}
      </svg>
      {children}
    </span>
  );
}

function CheckRow({
  ok,
  state,
  title,
  detail,
}: {
  ok: boolean;
  state?: Check['state'];
  title: string;
  detail: string;
}) {
  const stale = state === 'stale';
  return (
    <li style={{ display: 'flex', gap: 12, alignItems: 'flex-start' }}>
      <svg
        width="26"
        height="26"
        viewBox="0 0 26 26"
        role="img"
        aria-label={stale ? 'Superseded' : ok ? 'Passed' : 'Failed'}
        style={{ flex: 'none' }}
      >
        <circle
          cx="13"
          cy="13"
          r="12"
          fill={
            stale
              ? 'rgba(255,255,255,0.06)'
              : ok
                ? 'rgba(125,240,255,0.16)'
                : 'rgba(255,138,92,0.18)'
          }
          stroke={stale ? 'var(--muted)' : ok ? 'var(--cyan)' : 'var(--warn)'}
        />
        {stale ? (
          <path
            d="M8 13h10"
            fill="none"
            stroke="var(--muted)"
            strokeWidth="2.2"
            strokeLinecap="round"
          />
        ) : ok ? (
          <path
            d="M8 13.5l3.4 3.4L18 10"
            fill="none"
            stroke="var(--cyan)"
            strokeWidth="2.2"
            strokeLinecap="round"
          />
        ) : (
          <path
            d="M9 9l8 8M17 9l-8 8"
            fill="none"
            stroke="var(--warn)"
            strokeWidth="2.2"
            strokeLinecap="round"
          />
        )}
      </svg>
      <div style={{ display: 'flex', flexDirection: 'column' }}>
        <b style={{ fontWeight: 600 }}>{title}</b>
        <span style={{ fontSize: 14, color: 'var(--muted)' }}>{detail}</span>
      </div>
    </li>
  );
}

function Field({ k, v }: { k: string; v: string }) {
  return (
    <div
      style={{
        padding: '10px 14px',
        borderRadius: 12,
        background: 'rgba(6,11,22,0.6)',
        display: 'flex',
        flexDirection: 'column',
        minWidth: 0,
      }}
    >
      <span style={{ fontSize: 12, color: 'var(--dim)' }}>{k}</span>
      <span className="mono" style={{ fontSize: 14, overflowWrap: 'anywhere' }}>
        {v}
      </span>
    </div>
  );
}

function sparkline(points: HistoryPoint[]): string {
  if (points.length < 2) return '';
  // Oldest on the left. History arrives newest-first.
  const values = [...points]
    .reverse()
    .map((p) => Number(p.price_mantissa) * 10 ** p.expo);
  const min = Math.min(...values);
  const max = Math.max(...values);
  const span = max - min || 1;
  return values
    .map((v, i) => {
      const x = (i / (values.length - 1)) * 120;
      const y = 38 - ((v - min) / span) * 32;
      return `${x.toFixed(1)},${y.toFixed(1)}`;
    })
    .join(' ');
}

function ago(seconds: number): string {
  if (seconds < 0) return 'just now';
  if (seconds < 60) return `${Math.floor(seconds)} s ago`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
  return `${Math.floor(seconds / 3600)} h ago`;
}

export default function OraclePage() {
  const [publisher, setPublisher] = useState<Publisher | null>(null);
  const [feeds, setFeeds] = useState<FeedEntry[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [pq, setPq] = useState<PqWasm | null>(null);
  const [pqError, setPqError] = useState<string | null>(null);
  const [tamper, setTamper] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);
  /**
   * The publisher could not be reached, so everything shown came from devnet.
   *
   * Not the same as an error: every price this page displays is already on
   * chain, signed and verified by the program before it landed. What the
   * publisher adds is the ML-DSA attestation and the history, neither of which
   * fits on chain. Taking the whole page down because the laptop serving those
   * is asleep would hide working infrastructure behind a missing extra.
   */
  const [offline, setOffline] = useState(false);
  const [chainOnly, setChainOnly] = useState<Feed | null>(null);

  useEffect(() => {
    let live = true;
    void (async () => {
      try {
        const { publisher, feeds } = await api.feeds();
        if (!live) return;
        setPublisher(publisher);
        setFeeds(feeds);
        setSelected((prev) => prev ?? feeds[0]?.slug ?? null);
      } catch (e) {
        // The feed list is the one thing the browser cannot derive: an address
        // comes from the publisher's signing seed. Falling back to the
        // generated list keeps the page usable; the prices still come from
        // devnet, not from this file.
        if (!live) return;
        setOffline(true);
        setFeeds(FALLBACK_FEEDS);
        setSelected((prev) => prev ?? FALLBACK_FEEDS[0]?.slug ?? null);
        setError(String(e instanceof Error ? e.message : e));
      }
    })();
    // The signer is client-side only, and a failure here must not block the
    // ML-DSA checks, which need no wasm at all.
    void loadPq()
      .then((m) => live && setPq(m))
      .catch((e) => live && setPqError(String(e instanceof Error ? e.message : e)));
    return () => {
      live = false;
    };
  }, []);

  const load = useCallback(async (slug: string) => {
    setBusy(true);
    setError(null);
    try {
      // Compact history for the chart; two full records because verifying the
      // Winternitz signature needs the key the previous update committed to.
      const [attestation, chart, recent] = await Promise.all([
        api.latest(slug),
        api.history(slug, 50),
        api.history(slug, 2, true),
      ]);
      let feed: Feed | null = null;
      let feedError: string | undefined;
      try {
        feed = await readFeed(attestation.feed);
      } catch (e) {
        feedError = String(e instanceof Error ? e.message : e);
      }
      let signingKey: string | undefined;
      const previous = recent.points[1]?.payload_hex;
      if (previous) {
        try {
          signingKey = hex(decodePayload(unhex(previous)).nextKey);
        } catch {
          signingKey = undefined;
        }
      }
      setLoaded({ attestation, history: chart.points, feed, signingKey, feedError });
      setChainOnly(null);
      setOffline(false);
    } catch (e) {
      // No attestation. The feed account still has the signed price that
      // landed, the position it occupies and the key that will sign next, so
      // read those rather than showing nothing.
      setError(String(e instanceof Error ? e.message : e));
      setLoaded(null);
      const address =
        FALLBACK_FEEDS.find((f) => f.slug === slug)?.address ?? null;
      if (address) {
        try {
          const feed = await readFeed(address);
          setOffline(true);
          setChainOnly(feed);
        } catch {
          // Devnet is unreachable too. The banner already says the publisher
          // failed; there is nothing further to show.
          setChainOnly(null);
        }
      }
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    if (selected) void load(selected);
  }, [selected, load]);

  const verification: Verification | null = useMemo(() => {
    if (!loaded) return null;
    return verifyAttestation({
      attestation: loaded.attestation,
      feed: loaded.feed,
      signingKeyHex: loaded.signingKey,
      wotsVerify: pq?.wots_verify,
      tamper,
    });
  }, [loaded, pq, tamper]);

  const selectedFeed = feeds.find((f) => f.slug === selected) ?? null;
  const a = loaded?.attestation ?? null;

  return (
    <>
      <Nav current="/oracle" />

      <header
        className="wrap"
        style={{
          paddingTop: 28,
          paddingBottom: 32,
          display: 'flex',
          flexDirection: 'column',
          gap: 22,
        }}
      >
        <div
          style={{
            display: 'flex',
            flexDirection: 'column',
            gap: 12,
            maxWidth: 820,
          }}
        >
          <h1
            className="display"
            style={{
              margin: 0,
              fontSize: 44,
              lineHeight: 1.08,
              textWrap: 'balance',
            }}
          >
            Prices a quantum computer can&rsquo;t forge
          </h1>
          <p style={{ margin: 0, fontSize: 17, color: 'var(--muted)' }}>
            Every CoinGecko price is signed twice: ML-DSA-65 (NIST FIPS 204),
            checked in your browser, and a Winternitz one-time signature,
            checked on-chain by the Solana program. Each update uses a fresh
            key.
          </p>
        </div>
        <div
          style={{
            display: 'flex',
            flexWrap: 'wrap',
            borderRadius: 18,
            background: 'rgba(14,26,44,0.6)',
            border: '1px solid var(--line)',
          }}
        >
          {[
            {
              k: 'Publisher ID',
              v: publisher ? short(publisher.publisher_id, 4, 4) : '…',
              mono: true,
            },
            {
              k: 'ML-DSA-65 key',
              v: publisher ? short(publisher.mldsa_public_key, 4, 4) : '…',
              mono: true,
            },
            { k: 'Updates', v: 'Every 60 seconds', mono: false },
            {
              k: 'Publisher',
              v: `${feeds.length} feed${feeds.length === 1 ? '' : 's'}`,
              mono: false,
              live: true,
            },
          ].map((cell, i) => (
            <div
              key={cell.k}
              style={{
                flex: '1 1 200px',
                padding: '14px 20px',
                borderLeft: i === 0 ? undefined : '1px solid var(--line)',
                display: 'flex',
                flexDirection: 'column',
                minWidth: 0,
              }}
            >
              <span style={{ fontSize: 13, color: 'var(--dim)' }}>{cell.k}</span>
              <span
                className={cell.mono ? 'mono' : undefined}
                style={{
                  fontSize: 15,
                  fontWeight: cell.mono ? 500 : 600,
                  display: 'flex',
                  alignItems: 'center',
                  gap: 10,
                }}
              >
                {cell.live ? (
                  <span
                    style={{ position: 'relative', width: 10, height: 10 }}
                    aria-hidden="true"
                  >
                    <span
                      style={{
                        position: 'absolute',
                        inset: 0,
                        borderRadius: '50%',
                        background: 'var(--cyan)',
                      }}
                    />
                    <span
                      style={{
                        position: 'absolute',
                        inset: 0,
                        borderRadius: '50%',
                        background: 'var(--cyan)',
                        animation: 'ping 1.8s ease-out infinite',
                      }}
                    />
                  </span>
                ) : null}
                {cell.v}
              </span>
            </div>
          ))}
        </div>
      </header>

      {error ? (
        <section className="wrap" style={{ paddingBottom: 24 }}>
          <div
            className="card"
            style={{
              padding: 20,
              borderColor: 'var(--warn)',
              color: 'var(--warn-soft)',
            }}
          >
            <b>
              {offline
                ? 'The publisher is unreachable. Reading devnet directly.'
                : 'Could not reach the publisher API.'}
            </b>
            {offline ? (
              <p style={{ margin: '6px 0 0', color: 'var(--muted)' }}>
                Every price below is already on chain, signed by a one-time
                Winternitz key and verified by the program before it landed —
                none of it depends on the publisher being up. What is missing
                is the ML-DSA-65 attestation and the history chart, which are
                too large for an account and are served off chain.
              </p>
            ) : null}
            <p style={{ margin: '6px 0 0', color: 'var(--muted)' }}>{error}</p>
            <p style={{ margin: '6px 0 0', color: 'var(--muted)' }}>
              Start it with{' '}
              <code className="mono">
                cd services/oracle-publisher &amp;&amp; cargo run -- serve
              </code>
              .
            </p>
          </div>
        </section>
      ) : null}

      {chainOnly ? (
        <section className="wrap" style={{ paddingBottom: 24 }}>
          <div className="card" style={{ padding: 20 }}>
            <b>On chain, read from devnet</b>
            <p style={{ margin: '6px 0 12px', color: 'var(--muted)' }}>
              {selectedFeed?.label ?? selected} — the last signed update the
              program accepted.
            </p>
            <div
              style={{
                display: 'grid',
                gridTemplateColumns: 'repeat(auto-fit, minmax(220px, 1fr))',
                gap: 12,
              }}
            >
              <Field
                k="price"
                v={formatPrice(chainOnly.price, chainOnly.expo)}
              />
              <Field
                k="seq (key position)"
                v={String(chainOnly.seq)}
              />
              <Field
                k="published"
                v={ago(Date.now() / 1000 - Number(chainOnly.publishTs))}
              />
              <Field
                k="next signing key"
                v={short(chainOnly.currentKey)}
              />
              <Field
                k="publisher"
                v={
                  chainOnly.publisherId === FALLBACK_PUBLISHER_ID
                    ? `${short(chainOnly.publisherId)} — matches`
                    : `${short(chainOnly.publisherId)} — UNEXPECTED`
                }
              />
              <Field k="liquidity" v={`$${chainOnly.liquidityUsd}`} />
            </div>
            <p style={{ margin: '12px 0 0', color: 'var(--muted)' }}>
              <b>seq</b> is the Winternitz key position, not a counter: the key
              that signed update {String(chainOnly.seq)} can never sign again,
              and <b>next signing key</b> is the one committed to for the
              update after this.
            </p>
          </div>
        </section>
      ) : null}

      <section
        className="wrap"
        style={{
          paddingBottom: 16,
          display: 'flex',
          flexDirection: 'column',
          gap: 14,
        }}
      >
        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fit, minmax(300px, 1fr))',
            gap: 16,
          }}
        >
          {feeds.map((f) => {
            const live = f.slug === selected;
            const showing = live && a ? a : null;
            return (
              <button
                key={f.slug}
                type="button"
                onClick={() => setSelected(f.slug)}
                aria-pressed={live}
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  alignItems: 'flex-start',
                  gap: 12,
                  padding: 20,
                  borderRadius: 22,
                  textAlign: 'left',
                  cursor: 'pointer',
                  background: live
                    ? 'rgba(125,240,255,0.07)'
                    : 'rgba(14,26,44,0.55)',
                  border: live
                    ? '1px solid rgba(125,240,255,0.6)'
                    : '1px solid var(--line)',
                  boxShadow: live
                    ? '0 0 0 4px rgba(125,240,255,0.06), 0 24px 48px rgba(0,0,0,0.35)'
                    : undefined,
                }}
              >
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'baseline',
                    gap: 8,
                    width: '100%',
                  }}
                >
                  <span className="display" style={{ fontSize: 17 }}>
                    {f.label}
                  </span>
                  <span style={{ fontSize: 13, color: 'var(--dim)' }}>
                    {f.source === 'simple_price'
                      ? 'CoinGecko price'
                      : 'CoinGecko on-chain'}
                  </span>
                </div>
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    alignItems: 'flex-end',
                    gap: 12,
                    width: '100%',
                  }}
                >
                  <div
                    style={{
                      display: 'flex',
                      flexDirection: 'column',
                      alignItems: 'flex-start',
                      minWidth: 0,
                    }}
                  >
                    <span
                      className="display tabnum"
                      style={{ fontSize: 30, lineHeight: 1.15 }}
                    >
                      {showing ? `$${showing.price}` : '—'}
                    </span>
                    <span style={{ fontSize: 13, color: 'var(--muted)' }}>
                      {f.source === 'simple_price'
                        ? `CoinGecko id: ${f.source_key}`
                        : showing && showing.liquidity_usd > 0
                          ? `Pool liquidity $${(showing.liquidity_usd / 1e6).toFixed(2)}M`
                          : `Mint ${short(f.source_key, 4, 4)}`}
                    </span>
                  </div>
                  {live && loaded && loaded.history.length > 1 ? (
                    <svg width="120" height="44" viewBox="0 0 120 44" aria-hidden="true">
                      <polyline
                        points={sparkline(loaded.history)}
                        fill="none"
                        stroke="var(--cyan)"
                        strokeWidth="2"
                        strokeLinejoin="round"
                        strokeLinecap="round"
                        strokeDasharray="260"
                        style={{ animation: 'draw 1.4s ease-out both' }}
                      />
                    </svg>
                  ) : null}
                </div>
                <div
                  style={{
                    display: 'flex',
                    flexWrap: 'wrap',
                    gap: '6px 14px',
                    fontSize: 13,
                    color: 'var(--muted)',
                    width: '100%',
                  }}
                >
                  <span>Seq {showing ? showing.seq : '—'}</span>
                  <span>
                    Updated {showing ? ago(showing.age_secs) : '—'}
                  </span>
                </div>
                {live && verification ? (
                  <div
                    style={{
                      display: 'flex',
                      flexWrap: 'wrap',
                      gap: 6,
                      width: '100%',
                    }}
                  >
                    <Badge
                      ok={
                        verification.checks.find((c) => c.id === 'chain')?.ok ??
                        false
                      }
                      state={
                        verification.checks.find((c) => c.id === 'chain')?.state
                      }
                    >
                      WOTS on-chain
                    </Badge>
                    <Badge
                      ok={
                        verification.checks.find((c) => c.id === 'mldsa')?.ok ??
                        false
                      }
                    >
                      ML-DSA in browser
                    </Badge>
                  </div>
                ) : null}
              </button>
            );
          })}
        </div>
      </section>

      <section
        className="wrap"
        style={{
          paddingBottom: 48,
          display: 'flex',
          flexWrap: 'wrap',
          gap: 20,
          alignItems: 'flex-start',
        }}
      >
        <div
          className="card"
          style={{
            flex: '999 1 560px',
            padding: 26,
            display: 'flex',
            flexDirection: 'column',
            gap: 18,
            minWidth: 0,
          }}
        >
          <div
            style={{
              display: 'flex',
              flexWrap: 'wrap',
              justifyContent: 'space-between',
              alignItems: 'center',
              gap: 12,
            }}
          >
            <h2 className="display" style={{ margin: 0, fontSize: 21 }}>
              Latest attestation for {selectedFeed?.label ?? '…'}
            </h2>
            <label
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 10,
                minHeight: 44,
                cursor: 'pointer',
                fontSize: 15,
                fontWeight: 500,
                color: 'var(--warn-soft)',
              }}
            >
              <input
                type="checkbox"
                checked={tamper}
                onChange={(e) => setTamper(e.target.checked)}
                style={{ width: 20, height: 20, accentColor: 'var(--warn)' }}
              />
              Tamper with one byte
            </label>
          </div>

          {busy && !loaded ? (
            <p style={{ margin: 0, color: 'var(--muted)' }}>Loading…</p>
          ) : null}

          {verification ? (
            <ul
              style={{
                listStyle: 'none',
                margin: 0,
                padding: 0,
                display: 'flex',
                flexDirection: 'column',
                gap: 12,
              }}
            >
              {verification.checks.map((c) => (
                <CheckRow key={c.id} {...c} />
              ))}
            </ul>
          ) : null}

          {pqError ? (
            <p style={{ margin: 0, fontSize: 13, color: 'var(--warn-soft)' }}>
              The Winternitz check is unavailable: {pqError}
            </p>
          ) : null}
          {loaded?.feedError ? (
            <p style={{ margin: 0, fontSize: 13, color: 'var(--warn-soft)' }}>
              Could not read the feed account: {loaded.feedError}
            </p>
          ) : null}

          {a && verification?.decoded ? (
            <div
              style={{
                display: 'grid',
                gridTemplateColumns: 'repeat(auto-fit, minmax(150px, 1fr))',
                gap: 8,
              }}
            >
              <Field k="seq" v={String(verification.decoded.seq)} />
              <Field
                k="price (mantissa)"
                v={String(verification.decoded.price)}
              />
              <Field k="expo" v={String(verification.decoded.expo)} />
              <Field k="source_ts" v={String(verification.decoded.sourceTs)} />
              <Field k="publish_ts" v={String(verification.decoded.publishTs)} />
              <Field
                k="next key"
                v={short(hex(verification.decoded.nextKey), 6, 4)}
              />
            </div>
          ) : null}

          {a ? (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
              <span style={{ fontSize: 13, color: 'var(--dim)' }}>
                Signed payload (hex) — {a.payload_hex.length / 2} bytes, with
                the price mantissa highlighted
              </span>
              <p
                className="mono"
                style={{
                  margin: 0,
                  padding: 16,
                  borderRadius: 14,
                  background: '#030710',
                  fontSize: 13,
                  lineHeight: 1.75,
                  overflowWrap: 'anywhere',
                  color: tamper ? '#ffd2c2' : '#9fd9e8',
                  border: `1px solid ${tamper ? 'var(--warn)' : 'var(--line)'}`,
                  animation: tamper ? 'glitch .4s steps(2) 2' : undefined,
                }}
              >
                {a.payload_hex.slice(0, 208)}
                <span
                  style={{
                    background: tamper ? 'var(--warn)' : 'rgba(125,240,255,0.16)',
                    color: tamper ? '#1a0802' : 'var(--ink)',
                    padding: '1px 4px',
                    borderRadius: 4,
                    boxShadow: tamper
                      ? '0 0 16px rgba(255,138,92,0.8)'
                      : undefined,
                  }}
                >
                  {tamper
                    ? (unhex(a.payload_hex)[104] ^ 1)
                        .toString(16)
                        .padStart(2, '0')
                    : a.payload_hex.slice(208, 210)}
                </span>
                {a.payload_hex.slice(210)}
              </p>
            </div>
          ) : null}
        </div>

        <div
          style={{
            flex: '1 1 340px',
            display: 'flex',
            flexDirection: 'column',
            gap: 16,
            minWidth: 0,
          }}
        >
          <div
            className="card"
            style={{
              padding: 24,
              display: 'flex',
              flexDirection: 'column',
              gap: 12,
            }}
          >
            <h2 className="display" style={{ margin: 0, fontSize: 19 }}>
              Key rotation
            </h2>
            <p style={{ margin: 0, fontSize: 14, color: 'var(--muted)' }}>
              Winternitz keys sign exactly once. Each update commits to the next
              key, so a used signature can never be replayed.
            </p>
            <div
              style={{
                position: 'relative',
                display: 'flex',
                flexDirection: 'column',
                gap: 10,
                paddingLeft: 18,
              }}
            >
              <div
                aria-hidden="true"
                style={{
                  position: 'absolute',
                  left: 4,
                  top: 10,
                  bottom: 10,
                  width: 2,
                  background:
                    'linear-gradient(to bottom, rgba(125,240,255,0.15), var(--cyan), rgba(125,240,255,0.15))',
                }}
              />
              {a && verification?.decoded
                ? [
                    {
                      n: Number(verification.decoded.seq) + 1,
                      tag: 'Next, committed',
                      root: short(hex(verification.decoded.nextKey), 4, 4),
                      style: {
                        border: '1px dashed rgba(125,240,255,0.5)',
                        color: 'var(--cyan-soft)',
                        animation: 'settle .6s ease-out both',
                      } as const,
                    },
                    {
                      n: Number(verification.decoded.seq),
                      tag: 'Signed this update',
                      root: loaded?.signingKey
                        ? short(loaded.signingKey, 4, 4)
                        : 'from the previous update',
                      style: {
                        background: 'rgba(125,240,255,0.12)',
                        border: '1px solid var(--cyan)',
                        boxShadow: '0 0 24px rgba(125,240,255,0.18)',
                      } as const,
                    },
                    {
                      n: Number(verification.decoded.seq) - 1,
                      tag: 'Used, now useless',
                      root: '—',
                      style: {
                        background: 'rgba(6,11,22,0.6)',
                        color: 'var(--dim)',
                      } as const,
                    },
                  ]
                      .filter((k) => k.n >= 0)
                      .map((k) => (
                        <div
                          key={k.n}
                          style={{
                            display: 'flex',
                            flexDirection: 'column',
                            gap: 4,
                            padding: '12px 14px',
                            borderRadius: 14,
                            ...k.style,
                          }}
                        >
                          <div
                            style={{
                              display: 'flex',
                              justifyContent: 'space-between',
                              gap: 8,
                            }}
                          >
                            <b>Key #{k.n}</b>
                            <span style={{ fontSize: 13, fontWeight: 600 }}>
                              {k.tag}
                            </span>
                          </div>
                          <span className="mono" style={{ fontSize: 13 }}>
                            {k.root}
                          </span>
                        </div>
                      ))
                : null}
            </div>
          </div>

          <div
            className="card"
            style={{
              padding: 24,
              display: 'grid',
              gridTemplateColumns: 'repeat(2, minmax(0, 1fr))',
              gap: 16,
            }}
          >
            {[
              { k: 'On-chain verify', v: `${MEASURED.updateCu} CU` },
              { k: 'Transaction size', v: `${MEASURED.updateBytes} / 1,232 B` },
              { k: 'WOTS signature', v: `${MEASURED.wotsSigBytes} bytes` },
              { k: 'ML-DSA-65 signature', v: `${MEASURED.mldsaSigBytes} bytes` },
            ].map((s) => (
              <div
                key={s.k}
                style={{ display: 'flex', flexDirection: 'column', minWidth: 0 }}
              >
                <span style={{ fontSize: 12, color: 'var(--dim)' }}>{s.k}</span>
                <b className="display" style={{ fontSize: 17 }}>
                  {s.v}
                </b>
              </div>
            ))}
          </div>

          {a ? (
            <a
              href={explorerTx(a.tx_signature)}
              target="_blank"
              rel="noreferrer"
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                minHeight: 48,
                borderRadius: 14,
                border: '1px solid var(--line-strong)',
                color: 'var(--ink)',
                textDecoration: 'none',
                fontWeight: 600,
              }}
            >
              View last update on Solana Explorer
            </a>
          ) : null}
        </div>
      </section>

      <Footer left="Source data from CoinGecko simple and on-chain token prices" />
    </>
  );
}
