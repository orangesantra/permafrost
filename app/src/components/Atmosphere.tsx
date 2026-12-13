'use client';

import { type CSSProperties, type ReactNode, useMemo, useState } from 'react';

/**
 * The hero atmosphere from the design canvas: snow falling past a spotlight
 * that tracks the cursor, and the ice core it falls around.
 *
 * Every particle position comes from `hash(i)` rather than `Math.random`, so
 * the server and the client render byte-identical markup and React does not
 * complain about a hydration mismatch.
 */
const hash = (i: number) => {
  const x = Math.sin(i * 127.1 + 311.7) * 43758.5453;
  return x - Math.floor(x);
};

function useSnow(count: number, fallTo: number) {
  return useMemo(
    () =>
      Array.from({ length: count }, (_, i): CSSProperties => {
        const size = 1.5 + hash(i * 3.3) * 2.5;
        const dur = 14 + hash(i * 5.7) * 18;
        return {
          position: 'absolute',
          top: 0,
          left: `${(hash(i * 1.9) * 100).toFixed(2)}%`,
          width: size.toFixed(1) + 'px',
          height: size.toFixed(1) + 'px',
          borderRadius: '50%',
          background: '#fff',
          opacity: Number((0.4 + hash(i * 7.1) * 0.52).toFixed(2)),
          ['--fall-to' as string]: `${fallTo}px`,
          animation: `fall ${dur.toFixed(1)}s linear -${(hash(i * 9.3) * dur).toFixed(1)}s infinite`,
        };
      }),
    [count, fallTo],
  );
}

/**
 * Wraps a hero section. The snow is masked by a soft circle under the cursor,
 * so it only really shows where the reader is looking.
 */
export function Snowfield({
  count,
  fallTo,
  children,
  style,
}: {
  count: number;
  fallTo: number;
  children: ReactNode;
  style?: CSSProperties;
}) {
  const flakes = useSnow(count, fallTo);
  const [spot, setSpot] = useState<{ x: number; y: number } | null>(null);

  const mask = spot
    ? `radial-gradient(circle 110px at ${spot.x}px ${spot.y}px, #000 0%, #000 40%, rgba(0,0,0,0.12) 100%)`
    : 'linear-gradient(rgba(0,0,0,0.12), rgba(0,0,0,0.12))';

  return (
    <section
      onMouseMove={(event) => {
        const box = event.currentTarget.getBoundingClientRect();
        setSpot({
          x: Math.round(event.clientX - box.left),
          y: Math.round(event.clientY - box.top),
        });
      }}
      onMouseLeave={() => setSpot(null)}
      style={{ position: 'relative', overflow: 'hidden', ...style }}
    >
      <div
        aria-hidden="true"
        style={{
          position: 'absolute',
          inset: 0,
          pointerEvents: 'none',
          WebkitMaskImage: mask,
          maskImage: mask,
        }}
      >
        {flakes.map((flake, at) => (
          <span key={at} style={flake} />
        ))}
      </div>
      {children}
    </section>
  );
}

/**
 * The block of ice the product is named after: two drifting aurora blobs and
 * six shimmering ribbons behind a star field, with the horizon faded to black
 * so the core appears to sit on nothing.
 */
export function IceCore() {
  const stars = useMemo(
    () =>
      Array.from({ length: 42 }, (_, i): CSSProperties => {
        const size = 1 + Math.pow(hash(i * 4.1 + 2), 2) * 2.2;
        return {
          position: 'absolute',
          left: `${(3 + hash(i * 2.3 + 1) * 94).toFixed(1)}%`,
          top: `${(3 + hash(i * 6.1 + 3) * 94).toFixed(1)}%`,
          width: size.toFixed(1) + 'px',
          height: size.toFixed(1) + 'px',
          borderRadius: '50%',
          background: hash(i) > 0.5 ? '#d6f0ff' : '#fff',
          opacity: Number((0.3 + hash(i * 8.7) * 0.6).toFixed(2)),
          animation:
            i % 3 === 0
              ? `twinkle ${(2 + hash(i * 3.9) * 3).toFixed(1)}s ease-in-out infinite`
              : undefined,
        };
      }),
    [],
  );

  const ribbons = useMemo(
    () =>
      Array.from({ length: 6 }, (_, i): CSSProperties => ({
        position: 'absolute',
        top: 0,
        left: `${12 + i * 14}%`,
        width: `${9 + (i % 3) * 4}%`,
        height: `${40 + (i % 2) * 6}%`,
        background: `linear-gradient(${
          i % 2 ? 'rgba(40,85,242,0.3)' : 'rgba(56,242,255,0.3)'
        },rgba(56,242,255,0.12) 50%,rgba(56,242,255,0))`,
        filter: 'blur(5px)',
        animation: `shimmer ${(3.2 + i * 0.7).toFixed(1)}s ease-in-out -${i}s infinite`,
      })),
    [],
  );

  return (
    <div
      aria-hidden="true"
      style={{
        position: 'relative',
        zIndex: 0,
        marginTop: 4,
        width: 280,
        height: 344,
        flex: 'none',
        overflow: 'hidden',
        background: '#000',
        border: '1px solid rgba(170,228,255,0.16)',
        boxShadow:
          '0 30px 90px rgba(0,0,0,0.65), 0 0 60px rgba(42,185,255,0.14)',
      }}
    >
      <div
        style={{
          position: 'absolute',
          left: '-22%',
          top: '-28%',
          width: '92%',
          height: '72%',
          background:
            'radial-gradient(closest-side, rgba(40,85,242,0.85), rgba(40,85,242,0.32) 55%, rgba(40,85,242,0))',
          filter: 'blur(4px)',
          animation: 'drift 9s ease-in-out infinite',
        }}
      />
      <div
        style={{
          position: 'absolute',
          right: '-26%',
          top: '-24%',
          width: '96%',
          height: '66%',
          background:
            'radial-gradient(closest-side, rgba(56,242,255,0.92), rgba(56,242,255,0.42) 42%, rgba(40,85,242,0.14) 74%, rgba(56,242,255,0))',
          filter: 'blur(4px)',
          animation: 'drift2 11s ease-in-out infinite',
        }}
      />
      {ribbons.map((ribbon, at) => (
        <div key={at} style={ribbon} />
      ))}
      <div
        style={{
          position: 'absolute',
          left: 0,
          right: 0,
          top: '34%',
          height: '26%',
          background: 'linear-gradient(rgba(0,0,0,0), #000)',
        }}
      />
      <div
        style={{
          position: 'absolute',
          left: 0,
          right: 0,
          top: '59%',
          bottom: 0,
          background: '#000',
        }}
      />
      {stars.map((star, at) => (
        <span key={at} style={star} />
      ))}
      {/* Shot on black, so `screen` drops the background and leaves the ice. */}
      <img
        src="/permafrost-core.webp"
        alt=""
        style={{
          position: 'absolute',
          left: '9%',
          top: '19%',
          width: '82%',
          height: 'auto',
          opacity: 0.92,
          mixBlendMode: 'screen',
          animation: 'float 4.5s ease-in-out infinite',
        }}
      />
    </div>
  );
}

/**
 * The two-line headline: a muted first line, then a bracket-framed second line
 * whose closing phrase is cyan fading up into white.
 */
export function Headline({
  lead,
  plain,
  accent,
  size = 'clamp(40px, 6vw, 64px)',
}: {
  lead: string;
  plain: string;
  accent: string;
  size?: string;
}) {
  const type: CSSProperties = {
    fontFamily: 'var(--font-display), system-ui, sans-serif',
    fontSize: size,
    lineHeight: 1.15,
    letterSpacing: '-3px',
  };
  return (
    <div
      style={{
        position: 'relative',
        zIndex: 1,
        display: 'flex',
        flexDirection: 'column',
        alignItems: 'center',
        textAlign: 'center',
      }}
    >
      <h1 style={{ ...type, margin: 0, fontWeight: 500, color: 'var(--ink-2)' }}>
        {lead}
      </h1>
      <div
        className="brk"
        style={{
          ...type,
          display: 'flex',
          flexWrap: 'wrap',
          justifyContent: 'center',
          gap: '0 14px',
          padding: '2px 16px 6px',
          fontWeight: 600,
        }}
      >
        <span style={{ color: 'var(--ink)' }}>{plain}</span>
        <span
          style={{
            backgroundImage:
              'linear-gradient(0deg, var(--cyan) 33%, rgba(255,255,255,0.28) 100%)',
            WebkitBackgroundClip: 'text',
            backgroundClip: 'text',
            color: 'transparent',
          }}
        >
          {accent}
        </span>
      </div>
    </div>
  );
}
