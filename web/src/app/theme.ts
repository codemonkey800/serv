import { createRoot, createSignal, type Accessor } from 'solid-js';

export type ThemeMode = 'system' | 'light' | 'dark';
export type ResolvedTheme = 'light' | 'dark';

export const THEME_KEY = 'serv:theme';
const QUERY = '(prefers-color-scheme: dark)';
const MODES: readonly ThemeMode[] = ['system', 'light', 'dark'];

export interface Theme {
  mode: Accessor<ThemeMode>;
  /** What is actually showing. Viewers use it to switch their own themes. */
  resolved: Accessor<ResolvedTheme>;
  setMode: (m: ThemeMode) => void;
  /** system -> light -> dark -> system */
  cycle: () => void;
  dispose: () => void;
}

function readStored(): ThemeMode {
  try {
    const v = localStorage.getItem(THEME_KEY);
    if (v === 'light' || v === 'dark' || v === 'system') return v;
  } catch {
    // storage blocked
  }
  return 'system';
}

/** Creates the theme state and applies it to <html data-theme>. The app uses the singleton below. */
export function createTheme(): Theme {
  return createRoot((dispose) => {
    const mq = typeof matchMedia === 'function' ? matchMedia(QUERY) : undefined;
    const [mode, setModeSignal] = createSignal<ThemeMode>(readStored());
    const [systemDark, setSystemDark] = createSignal(!!mq?.matches);
    const resolve = (m: ThemeMode, sysDark: boolean): ResolvedTheme =>
      m === 'system' ? (sysDark ? 'dark' : 'light') : m;
    // No writes while the root is being created: Solid 2 forbids them in an owned scope.
    const [resolved, setResolved] = createSignal<ResolvedTheme>(resolve(mode(), systemDark()));
    document.documentElement.setAttribute('data-theme', resolved());

    const compute = (m: ThemeMode, sysDark: boolean) => {
      const r = resolve(m, sysDark);
      setResolved(r);
      document.documentElement.setAttribute('data-theme', r);
    };

    const onChange = (e: MediaQueryListEvent) => {
      setSystemDark(e.matches);
      compute(mode(), e.matches);
    };
    mq?.addEventListener('change', onChange);

    const setMode = (m: ThemeMode) => {
      setModeSignal(m);
      try {
        localStorage.setItem(THEME_KEY, m);
      } catch {
        // storage blocked
      }
      compute(m, !!mq?.matches);
    };

    return {
      mode,
      resolved,
      setMode,
      cycle: () => setMode(MODES[(MODES.indexOf(mode()) + 1) % MODES.length]),
      dispose: () => {
        mq?.removeEventListener('change', onChange);
        dispose();
      },
    };
  });
}

let instance: Theme | undefined;
/** The app-wide theme. Created on first use so importing this module has no side effects. */
export function theme(): Theme {
  return (instance ??= createTheme());
}

/** Resolved `light | dark` signal. */
export const resolvedTheme: Accessor<ResolvedTheme> = () => theme().resolved();
