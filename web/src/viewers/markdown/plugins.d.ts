// These markdown-it plugins ship without types.
declare module 'markdown-it-task-lists' {
  import type MarkdownItCtor from 'markdown-it';
  type MarkdownIt = InstanceType<typeof MarkdownItCtor>;
  const plugin: (md: MarkdownIt, opts?: { enabled?: boolean; label?: boolean; labelAfter?: boolean }) => void;
  export default plugin;
}

declare module 'markdown-it-footnote' {
  import type MarkdownItCtor from 'markdown-it';
  type MarkdownIt = InstanceType<typeof MarkdownItCtor>;
  const plugin: (md: MarkdownIt) => void;
  export default plugin;
}
