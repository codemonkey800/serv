import { render } from '@solidjs/testing-library';
import { createSignal, flush } from 'solid-js';
import { describe, expect, it } from 'vitest';
import Backdrop from './backdrop';

describe('Backdrop', () => {
  it('renders one aria-hidden row per line with its HTML in the pre', () => {
    const { container } = render(() => <Backdrop html={['<span>a</span>', 'b', '']} ref={() => {}} />);
    const hl = container.querySelector('.hl');
    expect(hl?.getAttribute('aria-hidden')).toBe('true');
    const rows = [...container.querySelectorAll('.hl .rows > .cl')];
    expect(rows).toHaveLength(3);
    expect(rows.map((r) => r.querySelector('pre')?.innerHTML)).toEqual(['<span>a</span>', 'b', '']);
    for (const r of rows) expect(r.querySelector('.ln')).not.toBeNull();
  });

  it('hands out the rows element', () => {
    let got: HTMLElement | undefined;
    const { container } = render(() => <Backdrop html={['x']} ref={(el) => (got = el)} />);
    expect(got).toBe(container.querySelector('.rows'));
  });

  it('keeps the other rows when one entry changes', () => {
    const [html, setHtml] = createSignal(['one', 'two', 'three']);
    const { container } = render(() => <Backdrop html={html()} ref={() => {}} />);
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
    const { container } = render(() => <Backdrop html={html()} ref={() => {}} />);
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
    const { container } = render(() => <Backdrop html={html()} ref={() => {}} />);
    const before = [...container.querySelectorAll('.cl')];
    setHtml(['a', 'new', 'b', 'c']);
    flush();
    const after = [...container.querySelectorAll('.cl')];
    expect(after).toHaveLength(4);
    expect(after[0]).toBe(before[0]);
    expect(after[2]).toBe(before[1]);
    expect(after[3]).toBe(before[2]);
  });
});
