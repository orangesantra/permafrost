process.env.NEXT_PUBLIC_API_BASE ||= 'http://127.0.0.1:9999';
process.env.NEXT_PUBLIC_RPC_URL ||= 'https://api.devnet.solana.com';
process.env.NEXT_PUBLIC_PROGRAM_ID ||= 'D1vxyeXUXu8fiLnExmCbeWAyzoDF3HXpS4bGYsEMdqsD';
const React = (await import('react')).default;
const { renderToStaticMarkup } = await import('react-dom/server');
globalThis.React = React;  // tsx emits the classic JSX runtime
const Page = (await import('./src/app/oracle/page.tsx')).default;
try {
  const html = renderToStaticMarkup(React.createElement(Page));
  console.log('rendered OK,', html.length, 'bytes');
} catch (e) {
  console.log('THROWN:', e.message);
  console.log((e.stack || '').split('\n').slice(0, 16).join('\n'));
}
