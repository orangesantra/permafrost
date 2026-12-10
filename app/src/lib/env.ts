/** Configuration, read once so a missing value fails loudly and in one place. */
function required(name: string, value: string | undefined): string {
  if (!value) {
    throw new Error(
      `${name} is not set. Copy app/.env.local.example to app/.env.local.`,
    );
  }
  return value.replace(/\/$/, '');
}

export const API_BASE = required(
  'NEXT_PUBLIC_API_BASE',
  process.env.NEXT_PUBLIC_API_BASE,
);
export const RPC_URL = required(
  'NEXT_PUBLIC_RPC_URL',
  process.env.NEXT_PUBLIC_RPC_URL,
);
export const PROGRAM_ID = required(
  'NEXT_PUBLIC_PROGRAM_ID',
  process.env.NEXT_PUBLIC_PROGRAM_ID,
);
