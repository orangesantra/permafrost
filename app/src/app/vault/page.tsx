import { Footer } from '@/components/Footer';
import { Nav } from '@/components/Nav';

export default function VaultPage() {
  return (
    <>
      <Nav current="/vault" />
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
        <h1 className="display" style={{ margin: 0, fontSize: 44, lineHeight: 1.08 }}>
          Your migration vault
        </h1>
        <p style={{ margin: 0, fontSize: 17, color: 'var(--muted)' }}>
          Phantom still works, up to a daily dollar limit priced by the
          quantum-safe oracle. Your quantum key has full control and can freeze
          Phantom out for good.
        </p>
        <div
          className="card"
          style={{ padding: 24, display: 'flex', flexDirection: 'column', gap: 10 }}
        >
          <b>Not wired up yet — but every piece it needs exists.</b>
          <p style={{ margin: 0, color: 'var(--muted)' }}>
            The program is deployed with all seven instructions, and{' '}
            <code className="mono">pq-wasm</code> signs withdrawals and lockdowns
            in the browser. The whole path has been exercised on devnet from a
            24-word recovery phrase: vault{' '}
            <code className="mono">A3VNMaqs…AbYc</code> was opened, funded, and
            spent through the quantum-safe path.
          </p>
          <p style={{ margin: 0, color: 'var(--muted)' }}>
            What is missing here is the wallet adapter and transaction building:
            Phantom pays the fee, while the Winternitz signature from{' '}
            <code className="mono">pq-wasm</code> is what authorises the move.
          </p>
        </div>
      </section>
      <Footer left="Limits priced by Permafrost's SOL/USD feed, sourced from CoinGecko" />
    </>
  );
}
