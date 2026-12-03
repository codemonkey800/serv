// Runs before first paint (blocking <script> in <head>): sets data-theme so the page never flashes.
// The shell's CSP forbids inline scripts, so this is a separate file. Keep in sync with src/app/theme.ts.
(function () {
  var mode = 'system';
  try {
    var saved = localStorage.getItem('serv:theme');
    if (saved === 'light' || saved === 'dark' || saved === 'system') mode = saved;
  } catch (e) {}
  var dark = mode === 'dark' || (mode === 'system' && window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches);
  document.documentElement.setAttribute('data-theme', dark ? 'dark' : 'light');
})();
