import { defineConfig, fontProviders } from 'astro/config';
import { offline } from './src/integrations/offline.ts';

// A static site: every file is built here and served as is; nothing runs on request.
// The base path is '/' unless the build names another (`astro build --base /LightTracker/`).
export default defineConfig({
  output: 'static',
  // Writes the offline worker, sw.js, once every other file of the site is written.
  integrations: [offline()],
  // Allow Vite dev/build to read the compiled WASM artifact from ../target/wasm-shipped.
  vite: {
    server: {
      fs: {
        allow: ['..'],
      },
    },
  },
  // No page is written in Markdown; Shiki's highlighter writes inline styles that the policy below would refuse.
  markdown: { syntaxHighlight: false },
  build: { format: 'directory' },
  trailingSlash: 'always',
  security: {
    csp: {
      // Permit WebAssembly execution (including AudioWorklet playback across browsers) without script eval.
      scriptDirective: {
        resources: ["'self'", "'wasm-unsafe-eval'"],
      },
      // The page talks to nothing but its own origin: no analytics, no CDN, no network beyond the site's files.
      directives: [
        "default-src 'self'",
        "connect-src 'self'",
        "img-src 'self' data: blob:",
        "media-src 'self' blob:",
        "font-src 'self'",
        "worker-src 'self'",
        "object-src 'none'",
        "base-uri 'self'",
        "form-action 'none'",
      ],
    },
  },
  fonts: [
    {
      provider: fontProviders.local(),
      name: 'Space Grotesk',
      cssVariable: '--font-ui',
      // The fallbacks are metric twins in src/styles/global.css, so nothing moves when the face arrives.
      fallbacks: [],
      options: {
        variants: [
          {
            src: ['@fontsource-variable/space-grotesk/files/space-grotesk-latin-wght-normal.woff2'],
            weight: '300 700',
            style: 'normal',
            display: 'swap',
          },
        ],
      },
    },
    {
      provider: fontProviders.local(),
      name: 'VT323',
      cssVariable: '--font-screen',
      fallbacks: [],
      options: {
        variants: [
          {
            src: ['@fontsource/vt323/files/vt323-latin-400-normal.woff2'],
            weight: 400,
            style: 'normal',
            display: 'block',
          },
        ],
      },
    },
  ],
});
