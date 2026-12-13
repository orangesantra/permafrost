'use client';

import { type CSSProperties, useEffect, useState } from 'react';

/**
 * A hero line that types itself, holds, backspaces, and moves to the next —
 * one per product, looping.
 *
 * Three things this has to get right that the effect usually does not:
 *
 *  - **No layout shift.** Every tagline is rendered into the same CSS grid
 *    cell, all but one hidden, so the cell is always as large as the longest
 *    of them. Without this the bracket frame resizes on every keystroke and
 *    the whole hero jitters.
 *  - **Reduced motion.** `prefers-reduced-motion` kills CSS animation already,
 *    but this runs on timers, so it has to opt out in script and settle on the
 *    first tagline.
 *  - **Screen readers.** The animated text is decorative and hidden from the
 *    accessibility tree; a real, static heading sits behind it. A live region
 *    that rewrites itself every 45ms is hostile to listen to.
 */
export type Tagline = { lead: string; plain: string; accent: string };

const TYPE_MS = 45;
const DELETE_MS = 22; // people backspace faster than they type
const HOLD_MS = 2600;
const GAP_MS = 450;

/** Line break between lead and the bracket line still costs one keystroke. */
const length = (t: Tagline) =>
  t.lead.length + 1 + t.plain.length + 1 + t.accent.length;

function visible(t: Tagline, n: number) {
  const afterLead = Math.max(0, n - t.lead.length - 1);
  const afterPlain = Math.max(0, afterLead - t.plain.length - 1);
  return {
    lead: t.lead.slice(0, n),
    plain: t.plain.slice(0, afterLead),
    accent: t.accent.slice(0, afterPlain),
  };
}

type Phase = 'hold' | 'delete' | 'type';

function Caret() {
  return (
    <span
      style={{
        display: 'inline-block',
        width: '0.06em',
        height: '0.78em',
        marginLeft: '0.04em',
        background: 'var(--cyan)',
        animation: 'blink 1s steps(1) infinite',
      }}
    />
  );
}

export function CyclingTagline({
  items,
  size = 'clamp(29px, 6vw, 64px)',
}: {
  items: Tagline[];
  size?: string;
}) {
  // The server renders the first tagline complete, and so does the first
  // client paint: anything else is a hydration mismatch.
  const [at, setAt] = useState(0);
  const [n, setN] = useState(() => length(items[0]));
  const [phase, setPhase] = useState<Phase>('hold');
  const [running, setRunning] = useState(false);

  useEffect(() => {
    let reduce = false;
    try {
      reduce = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    } catch {
      reduce = false;
    }
    if (!reduce) setRunning(true);
  }, []);

  useEffect(() => {
    if (!running) return;
    const full = length(items[at]);

    if (phase === 'hold') {
      const id = setTimeout(() => setPhase('delete'), HOLD_MS);
      return () => clearTimeout(id);
    }
    if (phase === 'delete') {
      if (n === 0) {
        const id = setTimeout(() => {
          setAt((x) => (x + 1) % items.length);
          setPhase('type');
        }, GAP_MS);
        return () => clearTimeout(id);
      }
      const id = setTimeout(() => setN((x) => x - 1), DELETE_MS);
      return () => clearTimeout(id);
    }
    if (n >= full) {
      setPhase('hold');
      return;
    }
    const id = setTimeout(() => setN((x) => x + 1), TYPE_MS);
    return () => clearTimeout(id);
  }, [running, at, n, phase, items]);

  const type: CSSProperties = {
    fontFamily: 'var(--font-display), system-ui, sans-serif',
    fontSize: size,
    lineHeight: 1.15,
    letterSpacing: '-0.05em',
    maxWidth: '100%',
  };

  const shown = visible(items[at], n);
  const caret = running && phase !== 'hold';
  const caretOnLead = caret && n <= items[at].lead.length;

  const render = (
    t: { lead: string; plain: string; accent: string },
    ghost: boolean,
    key?: number,
  ) => (
    <div
      key={key}
      aria-hidden="true"
      style={{
        gridArea: '1 / 1',
        display: 'flex',
        flexDirection: 'column',
        alignItems: 'center',
        textAlign: 'center',
        width: '100%',
        visibility: ghost ? 'hidden' : undefined,
      }}
    >
      <span style={{ ...type, fontWeight: 500, color: 'var(--ink-2)' }}>
        {t.lead || ' '}
        {!ghost && caretOnLead ? <Caret /> : null}
      </span>
      <span
        className="brk"
        style={{
          ...type,
          display: 'flex',
          flexWrap: 'wrap',
          justifyContent: 'center',
          gap: '0 14px',
          padding: '2px 16px 6px',
          fontWeight: 600,
          width: ghost ? undefined : '100%',
          boxSizing: 'border-box',
        }}
      >
        <span style={{ color: 'var(--ink)' }}>{t.plain || ' '}</span>
        <span
          style={{
            backgroundImage:
              'linear-gradient(0deg, var(--cyan) 33%, rgba(255,255,255,0.28) 100%)',
            WebkitBackgroundClip: 'text',
            backgroundClip: 'text',
            color: 'transparent',
          }}
        >
          {t.accent}
        </span>
        {!ghost && caret && !caretOnLead ? <Caret /> : null}
      </span>
    </div>
  );

  return (
    <div
      style={{
        position: 'relative',
        zIndex: 1,
        display: 'grid',
        width: 'max-content',
        maxWidth: '100%',
        margin: '0 auto',
      }}
    >
      {/* The real heading, for assistive tech and for anything that reads the
          page without running scripts. */}
      <h1 className="sr-only">
        {items
          .map((t) => `${t.lead} ${t.plain} ${t.accent}`)
          .join('. ')}
      </h1>
      {/* Every tagline occupies the same grid cell, so the cell is always as
          large as the longest one and nothing below ever moves. */}
      {items.map((t, i) => render(t, true, i))}
      {render(shown, false)}
    </div>
  );
}
