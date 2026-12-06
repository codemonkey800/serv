/// <reference types="vitest/config" />
import { defineConfig } from 'vite';
import solid from '@solidjs/vite-plugin';

const target = process.env.SERV_URL ?? 'http://127.0.0.1:8080';

export default defineConfig(({ command }) => ({
  // The dev server is mounted at /__serv/assets/. The build uses a relative base, so one
  // bundle works under any --path-prefix: chunks and assets resolve from import.meta.url,
  // and the server rewrites the shell's `./` references when it sends it (src/ui.rs).
  base: command === 'build' ? './' : '/__serv/assets/',
  plugins: [solid()],
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    // Hashed output lives under dist/immutable/, which the server caches forever.
    // Files from web/public/ land at the root of dist and are served no-cache.
    assetsDir: 'immutable',
    rolldownOptions: {
      output: {
        entryFileNames: 'immutable/[name]-[hash].js',
        chunkFileNames: 'immutable/[name]-[hash].js',
        assetFileNames: 'immutable/[name]-[hash][extname]',
      },
    },
  },
  server: {
    // Vite runs the proxy before its base and transform middleware, so the
    // asset base must be excluded or the dev UI itself is sent to serv.
    // Keys starting with ^ are regexes. serv has no WebSocket routes, and
    // proxying upgrades would also steal Vite's HMR socket.
    proxy: {
      '^/__serv/(?!assets(?:/|$))': { target, changeOrigin: true },
    },
  },
  test: {
    environment: 'jsdom',
    setupFiles: ['./src/test-setup.ts'],
  },
}));
