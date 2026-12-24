// Mermaid 12's gantt colours, node shadow and arrowheads, which v13's classic themes leave out.
import type { loadMermaid } from './mermaid';

/** `parse`'s account of a diagram: its type, and the config it sets for itself. */
export type Parsed = Exclude<Awaited<ReturnType<Awaited<ReturnType<typeof loadMermaid>>['parse']>>, false>;

const SHADOW = { dropShadow: 'drop-shadow(1px 2px 2px rgba(185, 185, 185, 1))' };
const ARROWS = { arrowheadGap: 4, arrowheadLength: 10.5, arrowheadWidth: 12.8 };
// `gridColor` is what Mermaid 12 showed, not what it set: its axis lines took the text colour.
const GANTT = {
  light: {
    sectionBkgColor: 'rgba(102, 102, 255, 0.49)',
    altSectionBkgColor: 'white',
    sectionBkgColor2: '#fff400',
    excludeBkgColor: '#eeeeee',
    taskBorderColor: '#534fbc',
    taskBkgColor: '#8a90dd',
    taskTextColor: 'white',
    taskTextOutsideColor: 'black',
    taskTextDarkColor: 'black',
    activeTaskBorderColor: '#534fbc',
    activeTaskBkgColor: '#bfc7ff',
    gridColor: 'currentColor',
    doneTaskBkgColor: 'lightgrey',
    doneTaskBorderColor: 'grey',
    critBorderColor: '#ff8888',
    critBkgColor: 'red',
    critTextColor: 'white',
    todayLineColor: 'red',
    vertLineColor: 'navy',
  },
  dark: {
    sectionBkgColor: 'hsl(52.9411764706, 28.813559322%, 58.431372549%)',
    altSectionBkgColor: '#333333',
    sectionBkgColor2: '#EAE8D9',
    excludeBkgColor: 'hsl(52.9411764706, 28.813559322%, 48.431372549%)',
    taskBorderColor: '#ffffff',
    taskBkgColor: 'hsl(180, 1.5873015873%, 35.3529411765%)',
    taskTextColor: 'hsl(28.5714285714, 17.3553719008%, 86.2745098039%)',
    taskTextOutsideColor: 'lightgrey',
    taskTextDarkColor: '#2c2c2c',
    activeTaskBorderColor: '#ffffff',
    activeTaskBkgColor: '#81B1DB',
    gridColor: 'currentColor',
    doneTaskBkgColor: 'lightgrey',
    doneTaskBorderColor: 'grey',
    critBorderColor: '#E83737',
    critBkgColor: '#E83737',
    critTextColor: 'hsl(28.5714285714, 17.3553719008%, 86.2745098039%)',
    todayLineColor: '#DB5757',
    vertLineColor: '#00BFFF',
  },
};

/**
 * Theme variables that bring back Mermaid 12's look. One set here beats a theme the diagram names,
 * so a diagram that names one gets none. Mermaid 12 drew no shadow or larger arrowhead on a
 * hand-drawn diagram, and next to none on a sequence diagram.
 */
export function v12Look(theme: 'light' | 'dark', parsed?: Parsed) {
  if (parsed?.config.theme) return {};
  const handDrawn = parsed?.config.look === 'handDrawn';
  return {
    ...GANTT[theme],
    ...(handDrawn ? {} : ARROWS),
    ...(handDrawn || parsed?.diagramType === 'sequence' ? {} : SHADOW),
  };
}
