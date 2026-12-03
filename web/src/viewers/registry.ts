import { lazy, type Component } from 'solid-js';
import type { EntryKind } from '../api/types';
import type { ViewerProps } from './types';

type Loader = () => Promise<{ default: Component<ViewerProps> }>;

/** Each kind maps to a lazy import of its viewer folder. `other` and `directory` use the fallback. */
export const loaders: Record<EntryKind, Loader> = {
  image: () => import('./image'),
  video: () => import('./video'),
  audio: () => import('./audio'),
  pdf: () => import('./pdf'),
  markdown: () => import('./markdown'),
  code: () => import('./code'),
  text: () => import('./code'),
  csv: () => import('./table'),
  json: () => import('./json'),
  archive: () => import('./archive'),
  font: () => import('./font'),
  html: () => import('./html'),
  other: () => import('./fallback'),
  directory: () => import('./fallback'),
};

const cache = new Map<Loader, Component<ViewerProps>>();

/** The lazy viewer component for a kind. */
export function viewerFor(kind: EntryKind): Component<ViewerProps> {
  const load = loaders[kind] ?? loaders.other;
  let c = cache.get(load);
  if (!c) {
    c = lazy(load);
    cache.set(load, c);
  }
  return c;
}
