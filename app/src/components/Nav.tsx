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
      style={{
        position: 'sticky',
        top: 0,
        zIndex: 5,
        height: 60,
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        gap: 4,
        background: 'rgba(12,14,21,0.86)',
        backdropFilter: 'blur(5px)',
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
    </nav>
  );
}
