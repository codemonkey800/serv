import { render } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { afterEach, describe, expect, it } from 'vitest';
import Backdrop, { type BackdropApi } from './backdrop';

describe('Backdrop', () => {
  it('renders one aria-hidden row per line with its HTML in the pre', () => {
    const { container } = render(() => <Backdrop html={['<span>a</span>', 'b', '']} text={['a', 'b', '']} wrap={false} ref={() => {}} />);
    const hl = container.querySelector('.hl');
    expect(hl?.getAttribute('aria-hidden')).toBe('true');
    const rows = [...container.querySelectorAll('.hl .rows > .cl')];
    expect(rows).toHaveLength(3);
    expect(rows.map((r) => r.querySelector('pre')?.innerHTML)).toEqual(['<span>a</span>', 'b', '']);
    for (const r of rows) expect(r.querySelector('.ln')).not.toBeNull();
  });

  it('hands out a handle that moves the rows with the field', () => {
    let api: BackdropApi | undefined;
    const { container } = render(() => <Backdrop html={['x']} text={['x']} wrap={false} ref={(a) => (api = a)} />);
    const field = document.createElement('textarea');
    Object.defineProperty(field, 'scrollTop', { value: 40 });
    Object.defineProperty(field, 'scrollLeft', { value: 7 });
    api!.sync(field);
    expect((container.querySelector('.rows') as HTMLElement).style.transform).toBe('translate(-7px, -40px)');
  });

  it('keeps the other rows when one entry changes', () => {
    const [html, setHtml] = createSignal(['one', 'two', 'three']);
    const { container } = render(() => <Backdrop html={html()} text={html()} wrap={false} ref={() => {}} />);
    const before = [...container.querySelectorAll('.cl')];
    setHtml(['one', '<b>TWO</b>', 'three']);
    flush();
    const after = [...container.querySelectorAll('.cl')];
    expect(after).toHaveLength(3);
    expect(after[0]).toBe(before[0]);
    expect(after[2]).toBe(before[2]);
    // The changed line is rewritten in place: a replaced row would renumber every row below it.
    expect(after[1]).toBe(before[1]);
    expect(after[1]?.querySelector('pre')?.innerHTML).toBe('<b>TWO</b>');
  });

  it('keeps rows after a removed line and renders a longer list', () => {
    const [html, setHtml] = createSignal(['a', 'b', 'c', 'd']);
    const { container } = render(() => <Backdrop html={html()} text={html()} wrap={false} ref={() => {}} />);
    const before = [...container.querySelectorAll('.cl')];
    setHtml(['a', 'c', 'd']);
    flush();
    let after = [...container.querySelectorAll('.cl')];
    expect(after.map((r) => r.querySelector('pre')?.innerHTML)).toEqual(['a', 'c', 'd']);
    expect(after[0]).toBe(before[0]);
    setHtml(['x', 'a', 'c', 'd', 'e', 'f']);
    flush();
    after = [...container.querySelectorAll('.cl')];
    expect(after.map((r) => r.querySelector('pre')?.innerHTML)).toEqual(['x', 'a', 'c', 'd', 'e', 'f']);
    setHtml([]);
    flush();
    expect(container.querySelectorAll('.cl')).toHaveLength(0);
  });

  it('keeps rows after an inserted line', () => {
    const [html, setHtml] = createSignal(['a', 'b', 'c']);
    const { container } = render(() => <Backdrop html={html()} text={html()} wrap={false} ref={() => {}} />);
    const before = [...container.querySelectorAll('.cl')];
    setHtml(['a', 'new', 'b', 'c']);
    flush();
    const after = [...container.querySelectorAll('.cl')];
    expect(after).toHaveLength(4);
    expect(after[0]).toBe(before[0]);
    expect(after[2]).toBe(before[1]);
    expect(after[3]).toBe(before[2]);
  });

  describe('with a layout', () => {
    // A layout for jsdom: each line takes 20px, in a textarea and as a row.
    const pitch = 20;
    const proto = HTMLTextAreaElement.prototype as unknown as Record<string, unknown>;
    const htmlProto = HTMLElement.prototype as unknown as Record<string, unknown>;
    const had = Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetTop');
    afterEach(() => {
      delete proto.scrollHeight;
      delete htmlProto.offsetHeight;
      if (had) Object.defineProperty(HTMLElement.prototype, 'offsetTop', had);
      else delete htmlProto.offsetTop;
    });
    const layout = () => {
      Object.defineProperty(HTMLTextAreaElement.prototype, 'scrollHeight', {
        configurable: true,
        get(this: HTMLTextAreaElement) {
          return Math.round(24 + this.value.split('\n').length * pitch);
        },
      });
      Object.defineProperty(HTMLElement.prototype, 'offsetTop', {
        configurable: true,
        get(this: HTMLElement) {
          return this.parentElement ? Array.prototype.indexOf.call(this.parentElement.children, this) * pitch : 0;
        },
      });
    };
    const fieldAt = (scrollTop: number) => {
      const f = document.createElement('textarea');
      Object.defineProperty(f, 'scrollTop', { value: scrollTop });
      Object.defineProperty(f, 'scrollLeft', { value: 0 });
      Object.defineProperty(f, 'clientHeight', { value: 400 });
      return f;
    };
    const many = (n: number) => Array.from({ length: n }, (_, i) => `l${i}`);
    const texts = (c: HTMLElement) => [...c.querySelectorAll('.cl pre')].map((p) => p.innerHTML);
    const numbers = (c: HTMLElement) => [...c.querySelectorAll('.cl .ln')].map((p) => p.getAttribute('data-n'));

    it('draws only the rows in view when it does not wrap, each numbered with its own line', () => {
      layout();
      let api!: BackdropApi;
      const { container } = render(() => <Backdrop html={many(3000)} text={many(3000)} wrap={false} ref={(a) => (api = a)} />);
      expect(container.querySelectorAll('.cl')).toHaveLength(0);
      api.sync(fieldAt(20 * 1000));
      const t = texts(container);
      expect(t.length).toBeLessThan(200);
      expect(t.length).toBeGreaterThan(40);
      const rows = container.querySelector('.rows') as HTMLElement;
      const first = Number(numbers(container)[0]) - 1;
      expect(t[0]).toBe(`l${first}`);
      expect(numbers(container)).toEqual(t.map((_, i) => String(first + i + 1)));
      expect(rows.classList.contains('win')).toBe(true);
      expect(rows.style.getPropertyValue('--lh')).toBe('20px');
      // The rows start where their first line is in the field.
      expect(rows.style.transform).toBe(`translate(0px, ${first * pitch - 20 * 1000}px)`);
      // The row for line 1000 sits under the view.
      expect(first).toBeLessThan(1000);
      expect(first + t.length).toBeGreaterThan(1020);
    });

    it('moves the window and rewrites the rows when the field scrolls far', () => {
      layout();
      let api!: BackdropApi;
      const { container } = render(() => <Backdrop html={many(3000)} text={many(3000)} wrap={false} ref={(a) => (api = a)} />);
      api.sync(fieldAt(0));
      expect(texts(container)[0]).toBe('l0');
      api.sync(fieldAt(20 * 2950));
      const first = Number(numbers(container)[0]) - 1;
      expect(first).toBeGreaterThan(2500);
      expect(texts(container)[0]).toBe(`l${first}`);
      expect(texts(container).at(-1)).toBe('l2999');
    });

    it('rewrites the visible rows when a line is inserted above them', () => {
      layout();
      let api!: BackdropApi;
      const [html, setHtml] = createSignal(many(3000));
      const { container } = render(() => <Backdrop html={html()} text={html()} wrap={false} ref={(a) => (api = a)} />);
      api.sync(fieldAt(20 * 1000));
      const first = Number(numbers(container)[0]) - 1;
      setHtml(['new', ...many(3000)]);
      flush();
      expect(texts(container)[0]).toBe(`l${first - 1}`);
      expect(numbers(container)[0]).toBe(String(first + 1));
    });

    it('with wrap on, places the rows by how many visual lines the lines above take', () => {
      layout();
      // A line of 11 to 20 characters wraps into 2 rows, of 21 to 30 into 3, and so on.
      Object.defineProperty(HTMLElement.prototype, 'offsetHeight', {
        configurable: true,
        get(this: HTMLElement) {
          return Math.max(1, Math.ceil((this.textContent ?? '').length / 10)) * pitch;
        },
      });
      // Every 10th line is 25 characters: 3 rows. The others ('l123') are 1 row.
      const lines = Array.from({ length: 3000 }, (_, i) => (i % 10 === 0 ? 'x'.repeat(25) : `l${i}`));
      let api!: BackdropApi;
      const { container } = render(() => <Backdrop html={lines} text={lines} wrap={true} ref={(a) => (api = a)} />);
      const rows = () => container.querySelector('.rows') as HTMLElement;
      // Line 1000 starts after 900 one-row lines and 100 three-row lines: 1200 rows.
      api.sync(fieldAt(pitch * 1200 + 0));
      const first = Number(numbers(container)[0]) - 1;
      expect(container.querySelectorAll('.cl').length).toBeLessThan(300);
      expect(first).toBeLessThan(1000);
      expect(first).toBeGreaterThan(800);
      const above = first + 2 * Math.ceil(first / 10);
      expect(rows().style.transform).toBe(`translate(0px, ${above * pitch - pitch * 1200}px)`);
      expect(rows().classList.contains('fix')).toBe(false);
    });

    it('with wrap on, a line that wraps only when edited is measured from its row', () => {
      layout();
      Object.defineProperty(HTMLElement.prototype, 'offsetHeight', {
        configurable: true,
        get(this: HTMLElement) {
          return Math.max(1, Math.ceil((this.textContent ?? '').length / 10)) * pitch;
        },
      });
      const base = Array.from({ length: 1000 }, (_, i) => `l${i}`);
      const [lines, setLines] = createSignal(base);
      let api!: BackdropApi;
      const { container } = render(() => <Backdrop html={lines()} text={lines()} wrap={true} ref={(a) => (api = a)} />);
      api.sync(fieldAt(pitch * 500));
      const rows = () => container.querySelector('.rows') as HTMLElement;
      const before = rows().style.transform;
      // Line 2 grows to 3 rows: the rows drawn start after it, so they move down by 2 rows.
      setLines(base.map((l, i) => (i === 2 ? 'x'.repeat(25) : l)));
      flush();
      api.sync(fieldAt(pitch * 500));
      const first = Number(numbers(container)[0]) - 1;
      expect(first).toBeGreaterThan(3);
      expect(rows().style.transform).toBe(`translate(0px, ${(first + 2) * pitch - pitch * 500}px)`);
      expect(before).toBe(`translate(0px, ${first * pitch - pitch * 500}px)`);
    });

    it('numbers every row of a small list, and does not window it', () => {
      layout();
      let api!: BackdropApi;
      const { container } = render(() => <Backdrop html={many(300)} text={many(300)} wrap={false} ref={(a) => (api = a)} />);
      api.sync(fieldAt(0));
      expect(container.querySelectorAll('.cl')).toHaveLength(300);
      expect(numbers(container)[299]).toBe('300');
    });

    it('draws every row when there is no layout to take the pitch from', () => {
      let api!: BackdropApi;
      const { container } = render(() => <Backdrop html={many(800)} text={many(800)} wrap={false} ref={(a) => (api = a)} />);
      api.sync(fieldAt(0));
      expect(container.querySelectorAll('.cl')).toHaveLength(800);
    });
  });
});
