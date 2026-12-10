export function Footer({ left }: { left: string }) {
  return (
    <footer
      className="wrap"
      style={{
        paddingTop: 16,
        paddingBottom: 32,
        display: 'flex',
        flexWrap: 'wrap',
        justifyContent: 'space-between',
        gap: 12,
        fontSize: 13,
        color: 'var(--dim)',
      }}
    >
      <span>{left}</span>
      <span>Hackathon build. Unaudited, demo-grade cryptography.</span>
    </footer>
  );
}
