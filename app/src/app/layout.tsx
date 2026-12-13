import type { Metadata } from 'next';
import { Azeret_Mono, Space_Grotesk } from 'next/font/google';

import './globals.css';

// No `weight`: both are variable fonts, and next/font's Google loader fails on
// an explicit weight list for them. Azeret Mono is the body face as well as
// the data face — this design is monospace throughout, and Space Grotesk is
// the only thing that is not.
const spaceGrotesk = Space_Grotesk({
  subsets: ['latin'],
  variable: '--font-display',
  display: 'swap',
});
const azeretMono = Azeret_Mono({
  subsets: ['latin'],
  variable: '--font-mono',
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
        className={`${spaceGrotesk.variable} ${azeretMono.variable}`}
        style={{ fontFamily: 'var(--font-mono), ui-monospace, monospace' }}
      >
        {children}
      </body>
    </html>
  );
}
