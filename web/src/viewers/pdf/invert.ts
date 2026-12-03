import { createSignal, type Accessor } from 'solid-js';
import { resolvedTheme } from '../../app/theme';

export const INVERT_KEY = 'serv:pdf-invert';

/** The user's saved choice, or null when they never toggled it. */
export function storedInvert(): boolean | null {
  try {
    const v = localStorage.getItem(INVERT_KEY);
    if (v === '1' || v === '0') return v === '1';
  } catch {
    // storage blocked
  }
  return null;
}

function saveInvert(on: boolean) {
  try {
    localStorage.setItem(INVERT_KEY, on ? '1' : '0');
  } catch {
    // storage blocked
  }
}

/**
 * Invert pages: follows the theme (on in dark) until the user toggles it, then their choice is
 * saved and wins. Shared by every PDF opened in this tab.
 */
const [choice, setChoice] = createSignal<boolean | null>(storedInvert());

export const inverted: Accessor<boolean> = () => choice() ?? resolvedTheme() === 'dark';

export function setInverted(on: boolean) {
  setChoice(on);
  saveInvert(on);
}

/** Tests: forget the in-memory choice and read storage again. */
export function resetInvert() {
  setChoice(storedInvert());
}
