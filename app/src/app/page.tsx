import Link from 'next/link';

import { Footer } from '@/components/Footer';
import { Nav } from '@/components/Nav';

export default function ScannerPage() {
  return (
    <>
      <Nav current="/" />
      <section
        className="wrap"
        style={{
          paddingTop: 32,
          paddingBottom: 56,
          display: 'flex',
          flexDirection: 'column',
          gap: 24,
          maxWidth: 820,
        }}
      >
        <h1
          className="display"
          style={{ margin: 0, fontSize: 46, lineHeight: 1.08, textWrap: 'balance' }}
        >
          Your Solana address is a public key. Quantum computers will read it.
        </h1>
        <p style={{ margin: 0, fontSize: 18, color: 'var(--muted)' }}>
          On Solana your address <em>is</em> your Ed25519 public key, the exact
          thing Shor&rsquo;s algorithm breaks. This page will scan a wallet and
          price everything that depends on that key, long-tail tokens included.
        </p>
        <div
          className="card"
          style={{ padding: 24, display: 'flex', flexDirection: 'column', gap: 10 }}
        >
          <b>The scanner is not wired up yet.</b>
          <p style={{ margin: 0, color: 'var(--muted)' }}>
            Its backend is live: the API prices a wallet through{' '}
            <code className="mono">/scan?mints=&lt;csv&gt;&amp;ids=&lt;csv&gt;</code>,
            so the CoinGecko key never reaches the browser. What is missing here
            is reading balances — <code className="mono">getBalance</code> plus{' '}
            <code className="mono">getTokenAccountsByOwner</code> for both the
            Token Program and Token-2022 — and the table that prices them.
          </p>
          <p style={{ margin: 0, color: 'var(--muted)' }}>
            The oracle page is wired end to end and is the one to look at first.
          </p>
          <Link
            href="/oracle"
            style={{
              alignSelf: 'flex-start',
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
            See the oracle
          </Link>
        </div>
      </section>
      <Footer left="Prices from the CoinGecko API, on Solana devnet" />
    </>
  );
}
