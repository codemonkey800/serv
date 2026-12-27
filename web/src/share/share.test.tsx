import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { info, resetInfo } from '../api/info';
import { syncRoute } from '../app/router';
import { setShowHidden } from '../browser/order';
import { toastItems } from '../lib/toast';
import { downloadCommand } from './command';
import { copyDownloadCommand, copyText, downloadHref, isLoopback, qrPath, shareableUrl, ShareBody, ShareMenu } from './index';

const baseInfo = {
  version: '1',
  rootName: 'r',
  writable: false,
  auth: false,
  tls: false,
  liveReload: false,
  thumbs: true,
  readme: true,
  ffmpeg: false,
  maxUpload: null,
  maxEdit: 1048576,
  trashExpiry: null,
  uploadExpiry: 86400,
  file: null,
};

async function loadInfo(lanUrls: string[]) {
  vi.stubGlobal(
    'fetch',
    vi.fn(async () => new Response(JSON.stringify({ ...baseInfo, lanUrls }), { status: 200 })),
  );
  await info();
  flush();
}

function go(url: string) {
  history.replaceState(null, '', url);
  syncRoute();
  flush();
}

const tick = () => new Promise((r) => setTimeout(r, 0));

beforeEach(() => {
  resetInfo();
  go('/');
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  // jsdom has no execCommand; tests define it per case.
  delete (document as { execCommand?: unknown }).execCommand;
});

describe('copyText', () => {
  it('uses navigator.clipboard in a secure context', async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    const exec = vi.fn(() => true);
    document.execCommand = exec;
    expect(await copyText('http://h/x')).toBe(true);
    expect(writeText).toHaveBeenCalledWith('http://h/x');
    expect(exec).not.toHaveBeenCalled();
  });

  it('falls back to a hidden textarea and execCommand outside a secure context', async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal('isSecureContext', false);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    let copied = '';
    document.execCommand = vi.fn((cmd: string) => {
      const ta = document.activeElement as HTMLTextAreaElement;
      copied = cmd === 'copy' ? ta.value : '';
      return true;
    });
    expect(await copyText('http://192.168.1.2:8080/a/')).toBe(true);
    expect(copied).toBe('http://192.168.1.2:8080/a/');
    expect(writeText).not.toHaveBeenCalled();
    expect(document.querySelector('textarea')).toBeNull();
  });

  it('falls back when the clipboard API rejects', async () => {
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('navigator', {
      ...navigator,
      clipboard: { writeText: vi.fn(async () => Promise.reject(new Error('denied'))) },
    });
    const exec = vi.fn(() => true);
    document.execCommand = exec;
    expect(await copyText('x')).toBe(true);
    expect(exec).toHaveBeenCalledWith('copy');
  });
});

describe('shareableUrl', () => {
  const lan = ['http://192.168.1.24:8080/', 'http://10.0.0.5:8080/'];

  it('substitutes the first LAN host on loopback hosts', () => {
    expect(shareableUrl('http://localhost:8080/pics/a%20b/?view#x', lan)).toBe(
      'http://192.168.1.24:8080/pics/a%20b/?view#x',
    );
    expect(shareableUrl('http://127.0.0.1:9000/', lan)).toBe('http://192.168.1.24:8080/');
    expect(shareableUrl('http://[::1]:8080/f', lan)).toBe('http://192.168.1.24:8080/f');
  });

  it('keeps non-loopback hosts, and loopback hosts with no LAN URLs', () => {
    expect(shareableUrl('http://192.168.1.50:8080/a/', lan)).toBe('http://192.168.1.50:8080/a/');
    expect(shareableUrl('http://my-box.local:8080/a/', lan)).toBe('http://my-box.local:8080/a/');
    expect(shareableUrl('http://localhost:8080/a/', [])).toBe('http://localhost:8080/a/');
  });

  it('recognises loopback names', () => {
    for (const h of ['localhost', 'app.localhost', '127.0.0.1', '127.1.2.3', '[::1]', '::1'])
      expect(isLoopback(h)).toBe(true);
    for (const h of ['192.168.1.2', 'example.com', '1270.0.0.1', 'localhost.example.com'])
      expect(isLoopback(h)).toBe(false);
  });
});

describe('qrPath', () => {
  it('draws dark modules for a valid QR symbol', () => {
    const { size, d } = qrPath('http://192.168.1.24:8080/');
    expect(size).toBeGreaterThanOrEqual(21);
    expect((size - 17) % 4).toBe(0);
    // The top-left finder pattern starts with a dark module at 0,0.
    expect(d.startsWith('M0 0h1v1h-1z')).toBe(true);
  });
});

describe('ShareBody', () => {
  it('shows the code and the link it holds', () => {
    const { container } = render(() => <ShareBody href="http://192.168.1.24:8080/a.txt?view" isFile />);
    expect(screen.getByRole('img', { name: 'QR code for this link' })).toBeTruthy();
    expect(container.querySelector('.qr-url')?.textContent).toBe('http://192.168.1.24:8080/a.txt?view');
  });

  it('keeps the link and Copy, with a note, when the link is too long for a QR code', () => {
    const href = 'http://192.168.1.24:8080/' + 'folder-name/'.repeat(250);
    const { container } = render(() => <ShareBody href={href} isFile={false} />);
    expect(screen.queryByRole('img')).toBeNull();
    expect(container.querySelector('.qr-url')).toBeNull();
    expect(screen.getByText('This link is too long for a QR code.')).toBeTruthy();
    expect((screen.getByLabelText('Link') as HTMLInputElement).value).toBe(href);
    expect(screen.getByRole('button', { name: 'Copy' })).toBeTruthy();
  });
});

describe('copyDownloadCommand', () => {
  const stubClipboard = () => {
    const writeText = vi.fn(async (_t: string) => {});
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    return writeText;
  };
  const messages = () => toastItems().map((t) => t.message);

  it('writes before it returns when the info is loaded, keeping the user gesture', async () => {
    await loadInfo([]);
    const writeText = stubClipboard();
    const done = copyDownloadCommand((i) => `get ${i?.rootName}`);
    expect(writeText).toHaveBeenCalledWith('get r');
    await done;
    expect(messages()).toContain('Command copied');
  });

  it('loads the info first when it has none', async () => {
    const writeText = stubClipboard();
    vi.stubGlobal('fetch', vi.fn(async () => new Response(JSON.stringify(baseInfo), { status: 200 })));
    await copyDownloadCommand((i) => `get ${i?.rootName}`);
    expect(writeText).toHaveBeenCalledWith('get r');
  });

  it('copies nothing and says so when the info cannot be loaded', async () => {
    const writeText = stubClipboard();
    vi.stubGlobal('fetch', vi.fn(async () => new Response('', { status: 500 })));
    const build = vi.fn(() => 'get');
    await copyDownloadCommand(build);
    expect(build).not.toHaveBeenCalled();
    expect(writeText).not.toHaveBeenCalled();
    expect(messages()).toContain('Could not copy the command');
  });
});

describe('downloadHref', () => {
  it('uses ?download for a file and the archive route for a folder', () => {
    expect(downloadHref('/a b/f#1.png', true)).toBe('/a%20b/f%231.png?download');
    expect(downloadHref('/a b/f#1.png', true, 'tar')).toBe('/a%20b/f%231.png?download');
    expect(downloadHref('/a b/', false)).toBe('/__serv/download?path=/a%20b/');
    expect(downloadHref('/a b/', false, 'zip')).toBe('/__serv/download?path=/a%20b/');
    expect(downloadHref('/a b/', false, 'tar')).toBe('/__serv/download?path=/a%20b/&format=tar');
    expect(downloadHref('/a b/', false, 'tar.gz')).toBe(
      '/__serv/download?path=/a%20b/&format=tar.gz',
    );
  });
});

describe('ShareMenu', () => {
  it('opens a popover with the link, a QR SVG of the LAN URL and the URL text', async () => {
    await loadInfo(['http://192.168.1.24:8080/']);
    go('/pics/2024/');
    expect(location.hostname).toBe('localhost');
    render(() => <ShareMenu />);
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.click(screen.getByLabelText('Share'));
    flush();
    const dlg = screen.getByRole('dialog', { name: 'Share link' });
    expect(dlg).toHaveTextContent('Share this folder');
    expect(screen.getByLabelText('Link')).toHaveValue(location.href);
    const svg = screen.getByRole('img', { name: /QR code/ });
    expect(svg.tagName.toLowerCase()).toBe('svg');
    expect(svg.querySelector('path')?.getAttribute('d')).toBe(
      qrPath('http://192.168.1.24:8080/pics/2024/').d,
    );
    expect(dlg).toHaveTextContent('http://192.168.1.24:8080/pics/2024/');
  });

  it('shows the current URL under the QR code when there is no LAN URL', async () => {
    await loadInfo([]);
    go('/pics/');
    render(() => <ShareMenu />);
    fireEvent.click(screen.getByLabelText('Share'));
    flush();
    expect(screen.getByRole('dialog')).toHaveTextContent(location.href);
  });

  it('closes on Escape and on an outside click', () => {
    render(() => <ShareMenu />);
    fireEvent.click(screen.getByLabelText('Share'));
    flush();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
    fireEvent.keyDown(document, { key: 'Escape' });
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
    fireEvent.click(screen.getByLabelText('Share'));
    flush();
    fireEvent.pointerDown(document.body);
    flush();
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('copies the current URL and toasts', async () => {
    const writeText = vi.fn(async () => {});
    vi.stubGlobal('isSecureContext', true);
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    go('/pics/');
    render(() => <ShareMenu />);
    fireEvent.click(screen.getByLabelText('Share'));
    flush();
    fireEvent.click(screen.getByText('Copy'));
    await tick();
    flush();
    expect(writeText).toHaveBeenCalledWith(location.href);
    expect(toastItems().map((t) => t.message)).toContain('Link copied');
  });

  describe('download', () => {
    const openMenu = () => {
      fireEvent.click(screen.getByLabelText('Download folder'));
      flush();
    };

    it('offers a folder download as a button that opens a format menu', () => {
      go('/pics/2024/');
      render(() => <ShareMenu />);
      const btn = screen.getByLabelText('Download folder');
      expect(btn.tagName.toLowerCase()).toBe('button');
      expect(btn).not.toHaveAttribute('href');
      expect(btn).toHaveAttribute('aria-expanded', 'false');
      expect(screen.queryByRole('menu')).toBeNull();
      openMenu();
      expect(btn).toHaveAttribute('aria-expanded', 'true');
      const menu = screen.getByRole('menu', { name: 'Download folder' });
      expect(menu).toHaveTextContent('Download as');
      const items = screen.getAllByRole('menuitem').filter((el) => el.tagName === 'A');
      expect(items.map((a) => a.getAttribute('href'))).toEqual([
        '/__serv/download?path=/pics/2024/',
        '/__serv/download?path=/pics/2024/&format=tar',
        '/__serv/download?path=/pics/2024/&format=tar.gz',
      ]);
      expect(items.map((a) => a.textContent)).toEqual(['Zip.zip', 'Tar.tar', 'Gzipped tar.tar.gz']);
      for (const a of items) expect(a).toHaveAttribute('download');
    });

    it('closes on Escape, returning focus to the button', () => {
      go('/pics/');
      render(() => <ShareMenu />);
      openMenu();
      expect(screen.getByRole('menu')).toBeInTheDocument();
      fireEvent.keyDown(document, { key: 'Escape' });
      flush();
      expect(screen.queryByRole('menu')).toBeNull();
      expect(screen.getByLabelText('Download folder')).toHaveFocus();
    });

    it('closes on an outside pointer-down', () => {
      go('/pics/');
      render(() => <ShareMenu />);
      openMenu();
      fireEvent.pointerDown(document.body);
      flush();
      expect(screen.queryByRole('menu')).toBeNull();
    });

    it('closes when an item is clicked', () => {
      go('/pics/');
      render(() => <ShareMenu />);
      openMenu();
      const tar = screen.getByRole('menuitem', { name: /^Tar\b/ });
      // jsdom does not navigate on anchor clicks with a download attribute; the click still bubbles.
      tar.addEventListener('click', (e) => e.preventDefault());
      fireEvent.click(tar);
      flush();
      expect(screen.queryByRole('menu')).toBeNull();
      expect(screen.getByLabelText('Download folder')).toHaveFocus();
    });

    describe('copy command', () => {
      const KINDS = ['curl-zip', 'curl-tar', 'curl-tar.gz', 'wget'] as const;
      const stubClipboard = (writeText = vi.fn(async (_t: string) => {})) => {
        vi.stubGlobal('isSecureContext', true);
        vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
        return writeText;
      };
      const copyItems = () =>
        screen.getAllByRole('menuitem').filter((el) => el.hasAttribute('data-copy'));

      it('lists a Copy command section with four items in order', () => {
        go('/pics/2024/');
        render(() => <ShareMenu />);
        openMenu();
        expect(screen.getByRole('menu')).toHaveTextContent('Copy command');
        const group = screen.getByRole('group', { name: 'Copy command' });
        expect(group).toContainElement(copyItems()[0]);
        expect(copyItems().map((el) => el.getAttribute('aria-label'))).toEqual([null, null, null, null]);
        const items = copyItems();
        expect(items.map((el) => el.getAttribute('data-copy'))).toEqual([...KINDS]);
        expect(items.map((el) => el.textContent)).toEqual([
          'curl.zip',
          'curl.tar',
          'curl.tar.gz',
          'wgetrecursive',
        ]);
        for (const el of items) expect(el.tagName).toBe('BUTTON');
      });

      it.each(KINDS)('copies the %s command, toasts, closes and refocuses', async (kind) => {
        go('/pics/2024/');
        await loadInfo([]);
        const writeText = stubClipboard();
        render(() => <ShareMenu />);
        openMenu();
        const item = copyItems().find((el) => el.getAttribute('data-copy') === kind)!;
        fireEvent.click(item);
        await tick();
        flush();
        expect(writeText).toHaveBeenCalledWith(
          downloadCommand(kind, {
            origin: location.origin,
            path: '/pics/2024/',
            rootName: 'r',
            auth: false,
            hidden: false,
          }),
        );
        expect(toastItems().map((t) => t.message)).toContain('Command copied');
        expect(screen.queryByRole('menu')).toBeNull();
        expect(screen.getByLabelText('Download folder')).toHaveFocus();
      });

      it('adds a USER placeholder when the server has logins', async () => {
        vi.stubGlobal(
          'fetch',
          vi.fn(
            async () =>
              new Response(JSON.stringify({ ...baseInfo, auth: true, lanUrls: [] }), {
                status: 200,
              }),
          ),
        );
        await info();
        flush();
        go('/pics/');
        const writeText = stubClipboard();
        render(() => <ShareMenu />);
        openMenu();
        fireEvent.click(copyItems()[0]);
        await tick();
        flush();
        expect(writeText.mock.calls[0]?.[0]).toContain('-u USER');
      });

      it('writes to the clipboard synchronously when info is loaded', async () => {
        go('/pics/');
        await loadInfo([]);
        const writeText = stubClipboard();
        render(() => <ShareMenu />);
        openMenu();
        fireEvent.click(copyItems()[0]);
        // No await between the click and the write, so Safari still sees the user gesture.
        expect(writeText).toHaveBeenCalledTimes(1);
        await tick();
        flush();
      });

      it('loads info first when it has not loaded yet', async () => {
        go('/pics/');
        vi.stubGlobal(
          'fetch',
          vi.fn(
            async () =>
              new Response(JSON.stringify({ ...baseInfo, auth: true, lanUrls: [] }), {
                status: 200,
              }),
          ),
        );
        const writeText = stubClipboard();
        render(() => <ShareMenu />);
        openMenu();
        fireEvent.click(copyItems()[0]);
        await tick();
        flush();
        expect(writeText.mock.calls[0]?.[0]).toContain('-u USER');
        expect(toastItems().map((t) => t.message)).toContain('Command copied');
      });

      it('toasts an error and copies nothing when info cannot load, then retries', async () => {
        go('/pics/');
        const fetchMock = vi.fn(async () => new Response('nope', { status: 500 }));
        vi.stubGlobal('fetch', fetchMock);
        const writeText = stubClipboard();
        render(() => <ShareMenu />);
        openMenu();
        fireEvent.click(copyItems()[0]);
        await tick();
        flush();
        expect(writeText).not.toHaveBeenCalled();
        expect(toastItems().map((t) => t.message)).toContain('Could not copy the command');

        fetchMock.mockImplementation(
          async () =>
            new Response(JSON.stringify({ ...baseInfo, auth: true, lanUrls: [] }), { status: 200 }),
        );
        openMenu();
        fireEvent.click(copyItems()[0]);
        await tick();
        flush();
        expect(writeText.mock.calls[0]?.[0]).toContain('-u USER');
      });

      it('copies a wget command with hidden files and the root name at /', async () => {
        go('/');
        await loadInfo([]);
        setShowHidden(true);
        try {
          const writeText = stubClipboard();
          render(() => <ShareMenu />);
          openMenu();
          fireEvent.click(copyItems().find((el) => el.getAttribute('data-copy') === 'wget')!);
          await tick();
          flush();
          const cmd = writeText.mock.calls[0]?.[0] ?? '';
          expect(cmd).toContain(`'${location.origin}/?raw&hidden=1'`);
          expect(cmd).toContain(`-P 'r'`);
        } finally {
          setShowHidden(false);
        }
      });

      it('toasts an error when the copy fails', async () => {
        go('/pics/');
        await loadInfo([]);
        stubClipboard(vi.fn(async (_t: string) => Promise.reject(new Error('denied'))));
        document.execCommand = vi.fn(() => false);
        render(() => <ShareMenu />);
        openMenu();
        fireEvent.click(copyItems()[3]);
        await tick();
        flush();
        expect(toastItems().map((t) => t.message)).toContain('Could not copy the command');
      });
    });
  });
});
