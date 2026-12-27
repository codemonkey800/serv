// What kind of pointer and how much room the app has.

/** True when the primary pointer is a finger: phones and tablets, not a laptop with a touch screen. */
export const isTouch = () => typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;

/** The width of the app's narrow layout, as in the CSS container queries. */
const NARROW = 640;

/** True when menus should be bottom sheets: on touch, or in a narrow app. Read when a menu opens. */
export function useSheet(): boolean {
  if (isTouch()) return true;
  // A width of 0 means nothing is laid out, which says nothing about how narrow the app is.
  const width = document.querySelector('.app')?.clientWidth ?? 0;
  return width > 0 && width <= NARROW;
}
