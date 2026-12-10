import Link from 'next/link';

const tabs = [
  { href: '/', label: 'Scanner' },
  { href: '/oracle', label: 'Oracle' },
  { href: '/vault', label: 'Vault' },
];

export function Nav({ current }: { current: string }) {
  return (
    <nav
      aria-label="Main"
      className="wrap"
      style={{
        paddingTop: 18,
        paddingBottom: 18,
        display: 'flex',
        flexWrap: 'wrap',
        alignItems: 'center',
        gap: '12px 20px',
      }}
    >
      <Link
        href="/"
        className="display"
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 10,
          color: 'var(--ink)',
          textDecoration: 'none',
          fontSize: 18,
        }}
      >
        <svg width="30" height="30" viewBox="0 0 30 30" aria-hidden="true">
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
        Permafrost
      </Link>
      <div
        style={{
          display: 'flex',
          flexWrap: 'wrap',
          gap: 2,
          padding: 4,
          borderRadius: 14,
          background: 'rgba(14,26,44,0.8)',
          border: '1px solid var(--line)',
          marginRight: 'auto',
        }}
      >
        {tabs.map((tab) => {
          const active = tab.href === current;
          return (
            <Link
              key={tab.href}
              href={tab.href}
              aria-current={active ? 'page' : undefined}
              style={{
                padding: '9px 16px',
                borderRadius: 10,
                textDecoration: 'none',
                fontSize: 15,
                fontWeight: active ? 600 : 500,
                background: active ? 'rgba(125,240,255,0.14)' : 'transparent',
                color: active ? 'var(--ink)' : 'var(--muted)',
              }}
            >
              {tab.label}
            </Link>
          );
        })}
      </div>
      <span
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          color: 'var(--muted)',
          fontSize: 14,
        }}
      >
        <span
          style={{
            width: 8,
            height: 8,
            borderRadius: '50%',
            background: 'var(--cyan)',
            boxShadow: '0 0 10px var(--cyan)',
            animation: 'breathe 2.4s ease-in-out infinite',
          }}
        />
        Solana devnet
      </span>
    </nav>
  );
}
