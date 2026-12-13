import Link from 'next/link';

const tabs = [
  { href: '/', label: 'Scanner' },
  { href: '/oracle', label: 'Oracle' },
  { href: '/vault', label: 'Vault' },
];

/** Three axes and a pair of arrowheads: a snowflake, drawn in one stroke weight. */
function Mark() {
  return (
    <svg width="26" height="26" viewBox="0 0 30 30" aria-hidden="true">
      <g
        stroke="var(--cyan)"
        strokeWidth="1.8"
        strokeLinecap="round"
        fill="none"
      >
        <path d="M15 3v24M4.6 9l20.8 12M4.6 21l20.8-12" />
        <path d="M12 5.8l3 2.6 3-2.6M12 24.2l3-2.6 3 2.6" />
      </g>
    </svg>
  );
}

export function Nav({ current }: { current: string }) {
  return (
    <nav aria-label="Main" className="nav">
      <Link
        href="/"
        style={{
          justifySelf: 'start',
          display: 'flex',
          alignItems: 'center',
          gap: 9,
          color: 'var(--ink)',
          textDecoration: 'none',
        }}
      >
        <Mark />
        <span
          className="display nav-wordmark"
          style={{ fontSize: 17, letterSpacing: '-0.5px' }}
        >
          Permafrost
        </span>
      </Link>

      <div style={{ display: 'flex', justifyContent: 'center', gap: 4 }}>
        {tabs.map((tab) => {
          const active = tab.href === current;
          return (
            <Link
              key={tab.href}
              href={tab.href}
              aria-current={active ? 'page' : undefined}
              style={{
                padding: 10,
                fontSize: 16,
                textDecoration: 'none',
                color: active ? 'var(--ink)' : 'var(--muted)',
              }}
            >
              {tab.label}
            </Link>
          );
        })}
      </div>

      {/* Balances the wordmark so the three sections sit optically centred. */}
      <span aria-hidden="true" />
    </nav>
  );
}
