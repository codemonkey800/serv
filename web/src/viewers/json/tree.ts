/** Node kinds. `Close` is the closing bracket row of an open container. */
export const Kind = { Object: 0, Array: 1, String: 2, Number: 3, Bool: 4, Null: 5, Close: 6 } as const;
export type Kind = (typeof Kind)[keyof typeof Kind];

/** Containers at a depth below this start open. */
export const DEFAULT_DEPTH = 2;

/**
 * A JSON document flattened in pre-order. Each container is followed by its children and then a
 * `Close` row. Node `i`'s subtree, close row included, ends just before `next[i]`.
 */
export interface Tree {
  size: number;
  kind: Kind[];
  depth: number[];
  parent: number[];
  next: number[];
  /** Object key or array index; null for the root and close rows. */
  key: (string | number | null)[];
  /** Leaf value; child count for containers. */
  value: unknown[];
}

const kindOf = (v: unknown): Kind => {
  if (v === null) return Kind.Null;
  if (Array.isArray(v)) return Kind.Array;
  switch (typeof v) {
    case 'object':
      return Kind.Object;
    case 'string':
      return Kind.String;
    case 'number':
      return Kind.Number;
    case 'boolean':
      return Kind.Bool;
    default:
      return Kind.Null;
  }
};

export const isContainer = (k: Kind) => k === Kind.Object || k === Kind.Array;

/** Flattens a parsed value. Iterative, so deep documents don't overflow the stack. */
export function buildTree(root: unknown): Tree {
  const t: Tree = { size: 0, kind: [], depth: [], parent: [], next: [], key: [], value: [] };
  const add = (k: Kind, d: number, p: number, key: string | number | null, value: unknown) => {
    const i = t.size++;
    t.kind.push(k);
    t.depth.push(d);
    t.parent.push(p);
    t.next.push(i + 1);
    t.key.push(key);
    t.value.push(value);
    return i;
  };
  // Work items: a value to add, or the index of a container to close.
  type Item = { v: unknown; d: number; p: number; key: string | number | null } | number;
  const stack: Item[] = [{ v: root, d: 0, p: -1, key: null }];
  while (stack.length) {
    const it = stack.pop()!;
    if (typeof it === 'number') {
      add(Kind.Close, t.depth[it]!, it, null, null);
      t.next[it] = t.size;
      continue;
    }
    const k = kindOf(it.v);
    if (!isContainer(k)) {
      add(k, it.d, it.p, it.key, it.v);
      continue;
    }
    const entries: [string | number, unknown][] =
      k === Kind.Array ? (it.v as unknown[]).map((x, j) => [j, x]) : Object.entries(it.v as object);
    const i = add(k, it.d, it.p, it.key, entries.length);
    stack.push(i);
    for (let j = entries.length - 1; j >= 0; j--) stack.push({ v: entries[j]![1], d: it.d + 1, p: i, key: entries[j]![0] });
  }
  return t;
}

/** Open flags with every container shallower than `depth` open. */
export function openToDepth(t: Tree, depth = DEFAULT_DEPTH): Uint8Array {
  const open = new Uint8Array(t.size);
  for (let i = 0; i < t.size; i++) if (isContainer(t.kind[i]!) && t.depth[i]! < depth) open[i] = 1;
  return open;
}

/** Open flags with every container open. */
export function openAll(t: Tree): Uint8Array {
  return openToDepth(t, Infinity);
}

/** Open flags with only the root open, so its direct children show. */
export function collapseAll(t: Tree): Uint8Array {
  return openToDepth(t, 1);
}

/** Node indices to show, in order. A closed container hides its subtree and its close row. */
export function visibleNodes(t: Tree, open: Uint8Array): number[] {
  const out: number[] = [];
  let i = 0;
  while (i < t.size) {
    out.push(i);
    i = isContainer(t.kind[i]!) && !open[i] ? t.next[i]! : i + 1;
  }
  return out;
}

const IDENT = /^[A-Za-z_$][\w$]*$/;

/** JSONPath-style path of a node, such as `$.items[3].name` or `$["a key"]`. */
export function pathOf(t: Tree, i: number): string {
  const parts: string[] = [];
  for (let n = t.kind[i] === Kind.Close ? t.parent[i]! : i; n >= 0; n = t.parent[n]!) {
    const k = t.key[n];
    if (k === null || k === undefined) break;
    parts.push(typeof k === 'number' ? `[${k}]` : IDENT.test(k) ? `.${k}` : `[${JSON.stringify(k)}]`);
  }
  return '$' + parts.reverse().join('');
}

/** "3 keys" or "1 item". */
export function countLabel(k: Kind, n: number): string {
  return k === Kind.Array ? `${n} ${n === 1 ? 'item' : 'items'}` : `${n} ${n === 1 ? 'key' : 'keys'}`;
}
