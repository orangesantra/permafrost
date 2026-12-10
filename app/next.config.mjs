/**
 * The wasm package is loaded at runtime from `public/pq/`, not bundled, so
 * there is no `asyncWebAssembly` experiment here and nothing to configure for
 * Turbopack either. `npm run wasm` builds it and copies it in.
 *
 * Why: wasm-pack's `--target bundler` output needs per-bundler setup that
 * differs between webpack and Turbopack, and Next switches between them. A
 * plain `fetch` of a static file behaves the same under both.
 */
const nextConfig = {
  reactStrictMode: true,
};
export default nextConfig;
