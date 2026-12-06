import { fireEvent, render, screen } from '@solidjs/testing-library';
import { flush } from 'solid-js';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { info, resetInfo } from '../api/info';
import { syncRoute } from '../app/router';
import { toastItems } from '../lib/toast';
import { copyText, downloadHref, isLoopback, qrPath, shareableUrl, ShareMenu } from './index';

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
      const items = screen.getAllByRole('menuitem');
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

    it('keeps a direct link in a file view', () => {
      go('/pics/a b.png?view');
      render(() => <ShareMenu />);
      const link = screen.getByLabelText('Download file');
      expect(link).toHaveAttribute('href', '/pics/a%20b.png?download');
      expect(screen.queryByLabelText('Download folder')).toBeNull();
      expect(screen.queryByRole('menu')).toBeNull();
    });
  });
});
