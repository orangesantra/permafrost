import type { Metadata } from 'next';
import { Geist, Geist_Mono, Unbounded } from 'next/font/google';

import './globals.css';

// No `weight`: all three are variable fonts, and next/font's Google loader
// fails on an explicit weight list for them.
const unbounded = Unbounded({
  subsets: ['latin'],
  variable: '--font-unbounded',
  display: 'swap',
});
const geist = Geist({
  subsets: ['latin'],
  variable: '--font-geist',
  display: 'swap',
});
const geistMono = Geist_Mono({
  subsets: ['latin'],
  variable: '--font-geist-mono',
  display: 'swap',
});

export const metadata: Metadata = {
  title: 'Permafrost — quantum-safe oracle and migration vault',
  description:
    'CoinGecko prices signed with ML-DSA-65 and Winternitz one-time signatures, verified in your browser and on Solana.',
};

export default function RootLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  return (
    <html lang="en">
      <body
        className={`${unbounded.variable} ${geist.variable} ${geistMono.variable}`}
        style={{ fontFamily: 'var(--font-geist), system-ui, sans-serif' }}
      >
        {children}
      </body>
    </html>
  );
}
