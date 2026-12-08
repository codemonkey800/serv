// @vitest-environment node
import { createServer as createHttpServer, type Server } from 'node:http';
import type { AddressInfo } from 'node:net';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import { createServer, resolveConfig, type ViteDevServer } from 'vite';

// Boots the real dev server from vite.config.ts against a stub serv, so the
// proxy table is checked the way `pnpm dev` uses it.
describe('vite dev proxy', () => {
  let stub: Server;
  let vite: ViteDevServer;
  let base: string;
  const proxied: string[] = [];

  beforeAll(async () => {
    stub = createHttpServer((req, res) => {
      proxied.push(req.url ?? '');
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end('{"from":"serv"}');
    });
    await new Promise<void>((resolve) => stub.listen(0, '127.0.0.1', resolve));
    const { port } = stub.address() as AddressInfo;
    process.env.SERV_URL = `http://127.0.0.1:${port}`;

    vite = await createServer({
      configFile: fileURLToPath(new URL('./vite.config.ts', import.meta.url)),
      root: fileURLToPath(new URL('.', import.meta.url)),
      logLevel: 'silent',
      server: { port: 0, host: '127.0.0.1', strictPort: false, hmr: false },
    });
    await vite.listen();
    const addr = vite.httpServer?.address() as AddressInfo;
    base = `http://127.0.0.1:${addr.port}`;
  }, 30_000);

  afterAll(async () => {
    await vite?.close();
    await new Promise<void>((resolve) => stub?.close(() => resolve()));
    delete process.env.SERV_URL;
  });

  it('serves the app page and its modules from Vite, not serv', async () => {
    proxied.length = 0;
    const page = await fetch(`${base}/__serv/assets/`);
    expect(page.status).toBe(200);
    expect(page.headers.get('content-type')).toMatch(/text\/html/);
    expect(await page.text()).toContain('src/main.tsx');

    const main = await fetch(`${base}/__serv/assets/src/main.tsx`);
    expect(main.status).toBe(200);
    expect(main.headers.get('content-type')).toMatch(/javascript/);

    const client = await fetch(`${base}/__serv/assets/@vite/client`);
    expect(client.status).toBe(200);
    expect(client.headers.get('content-type')).toMatch(/javascript/);

    // The base without its trailing slash also stays with Vite.
    const bare = await fetch(`${base}/__serv/assets`);
    expect(bare.headers.get('content-type')).not.toMatch(/json/);

    expect(proxied).toEqual([]);
  });

  it('proxies serv routes outside the asset base', async () => {
    proxied.length = 0;
    const info = await fetch(`${base}/__serv/api/info`);
    expect(await info.json()).toEqual({ from: 'serv' });
    const thumb = await fetch(`${base}/__serv/thumb?path=a.png&size=128`);
    expect(thumb.status).toBe(200);
    expect(proxied).toEqual(['/__serv/api/info', '/__serv/thumb?path=a.png&size=128']);
  });
});

// One bundle has to serve under any --path-prefix, so the build is relative while the
// dev server stays at the asset mount.
describe('vite base', () => {
  const configFile = fileURLToPath(new URL('./vite.config.ts', import.meta.url));

  it('is relative for the build and the asset mount for the dev server', async () => {
    expect((await resolveConfig({ configFile }, 'build')).base).toBe('./');
    expect((await resolveConfig({ configFile }, 'serve')).base).toBe('/__serv/assets/');
  });
});
