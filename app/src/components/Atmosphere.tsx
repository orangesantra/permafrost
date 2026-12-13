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

  // Feather every edge so the scene dissolves into the page instead of ending
  // at a rectangle. The old version drew four of them at once: a #000 fill, a
  // 1px border, a box-shadow and an `overflow: hidden` clip, all against a
  // page that is #0c0e15 rather than black.
  // The radii matter more than they look: a mask only reaches transparent if
  // its ellipse is no wider than the box's half-width. At 74% of 280px the
  // x-radius was 207px against a 140px half-width, so the edge was still
  // ~57% opaque and the rectangle survived. 50% x 42% lands on zero at every
  // edge.
  const feather =
    'radial-gradient(ellipse 50% 42% at 50% 42%, #000 34%, rgba(0,0,0,0.5) 64%, transparent 100%)';
  // The ice is masked too. `screen` alone would be enough only while the
  // backdrop stays pure black, and a stacking context above it is enough to
  // bring its own black square back.
  const iceFeather =
    'radial-gradient(ellipse 78% 78% at 50% 50%, #000 62%, rgba(0,0,0,0.6) 84%, transparent 100%)';

  return (
    <div
      aria-hidden="true"
      style={{
        position: 'relative',
        marginTop: 4,
        width: 280,
        height: 344,
        flex: 'none',
      }}
    >
      {/* An unbounded glow, so the light has no edge of its own. */}
      <div
        style={{
          position: 'absolute',
          inset: '-28%',
          background:
            'radial-gradient(closest-side, rgba(42,185,255,0.22), rgba(42,185,255,0.07) 55%, rgba(42,185,255,0))',
        }}
      />
      <div
        style={{
          position: 'absolute',
          inset: 0,
          overflow: 'hidden',
          WebkitMaskImage: feather,
          maskImage: feather,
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
        {stars.map((star, at) => (
          <span key={at} style={star} />
        ))}
      </div>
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
          WebkitMaskImage: iceFeather,
          maskImage: iceFeather,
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
  size = 'clamp(29px, 6vw, 64px)',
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
    // In em, not px: -3px is the design's value at 64px, and the same ratio
    // keeps the tracking honest once clamp() scales the type down on a phone.
    letterSpacing: '-0.05em',
    // A flex child sizes to its content, so without this the headline runs
    // past a narrow viewport and `overflow: hidden` clips it mid-word rather
    // than wrapping.
    maxWidth: '100%',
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
        width: '100%',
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
