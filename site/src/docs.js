// Docs pages only; the landing page has main.js. The pages read fully without this script: it shows
// the theme and copy buttons, closes the panels of the narrow layout and marks the section being read.
(() => {
  'use strict';

  // The theme code is a copy of main.js's, so that the landing page needn't load a shared file.
  // docs-js.test.mjs keeps the two in step.
  function resolveTheme(stored, systemPrefersDark) {
    if (stored === 'light' || stored === 'dark') return stored;
    return systemPrefersDark ? 'dark' : 'light';
  }

  function nextTheme(current) {
    if (current === 'system') return 'light';
    if (current === 'light') return 'dark';
    return 'system';
  }

  // A docs page has two theme buttons: an icon in the header and a labelled row in Menu.
  function setupTheme() {
    const key = 'serv-site-theme';
    const system = matchMedia('(prefers-color-scheme: dark)');
    const buttons = document.querySelectorAll('[data-theme-toggle]');
    const icons = { system: '#i-monitor', light: '#i-sun', dark: '#i-moon' };
    function storedSetting() {
      try {
        const stored = localStorage.getItem(key);
        if (stored === 'light' || stored === 'dark') return stored;
      } catch {
        // Use the system setting when storage is unavailable.
      }
      return 'system';
    }
    let setting = storedSetting();

    function render() {
      document.documentElement.dataset.theme = resolveTheme(setting, system.matches);
      for (const button of buttons) {
        const label = button.querySelector('span');
        if (label) {
          label.textContent = 'Theme: ' + setting[0].toUpperCase() + setting.slice(1);
        } else {
          button.setAttribute('aria-label', 'Theme: ' + setting);
          button.title = 'Theme: ' + setting;
        }
        button.querySelector('use').setAttribute('href', icons[setting]);
      }
    }

    for (const button of buttons) {
      button.addEventListener('click', () => {
        setting = nextTheme(setting);
        try {
          localStorage.setItem(key, setting);
        } catch {
          // Keep the choice for the current visit.
        }
        render();
      });
    }
    system.addEventListener('change', render);
    // Back can restore a page as it was left, with a theme that was changed on a later one.
    addEventListener('pageshow', (event) => {
      if (!event.persisted) return;
      setting = storedSetting();
      render();
    });
    render();
    for (const button of buttons) button.hidden = false;
  }

  // Scrolls a panel or side column so that the link to where the reader is shows in it.
  function keepVisible(link) {
    const box = link.closest('.rail, .menu');
    // Hidden in this layout.
    if (!box.clientHeight) return;
    const at = link.getBoundingClientRect();
    const frame = box.getBoundingClientRect();
    if (at.top < frame.top + 40 || at.bottom > frame.bottom - 40) {
      box.scrollTop += at.top - frame.top - box.clientHeight / 3;
    }
  }

  // The panels are <details>, which open and close by themselves. This also closes one after a
  // choice, on Escape, on a press outside and when focus moves on.
  function setupPanels(bar) {
    const document = bar.ownerDocument;
    const opened = () => bar.querySelector('details[open]');
    const close = () => {
      const panel = opened();
      if (panel) panel.open = false;
    };
    document.addEventListener('click', (event) => {
      if (!bar.contains(event.target) || event.target.closest('a')) close();
    });
    document.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape' || !opened()) return;
      opened().querySelector('summary').focus();
      close();
    });
    bar.addEventListener('focusout', (event) => {
      if (event.relatedTarget && !bar.contains(event.relatedTarget)) close();
    });
    // A panel opens with the guide or section being read in view. `toggle` doesn't bubble.
    bar.addEventListener(
      'toggle',
      () => {
        const link = bar.querySelector('details[open] :is(.guide-nav, .toc) [aria-current]');
        if (link) keepVisible(link);
      },
      true,
    );
  }

  async function copyText(text, document) {
    const { navigator } = document.defaultView;
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch {
      // Clipboard access can be denied even when the API is present.
    }

    const focused = document.activeElement;
    const field = document.createElement('textarea');
    field.className = 'clipboard-field';
    field.value = text;
    field.readOnly = true;
    document.body.append(field);
    field.focus({ preventScroll: true });
    field.select();
    try {
      return document.execCommand('copy');
    } catch {
      return false;
    } finally {
      field.remove();
      focused.focus({ preventScroll: true });
    }
  }

  // Copies the code block the button sits in.
  function setupCopy(button) {
    const document = button.ownerDocument;
    const code = button.parentElement.querySelector('code');
    const label = button.querySelector('span');
    const icon = button.querySelector('use');
    const status = document.querySelector('#copy-status');
    let timeout;
    let attempt = 0;

    function render(text, glyph) {
      label.textContent = text;
      icon.setAttribute('href', glyph);
    }

    button.addEventListener('click', async () => {
      const currentAttempt = ++attempt;
      clearTimeout(timeout);
      status.textContent = '';
      const copied = await copyText(code.textContent.trimEnd(), document);
      if (currentAttempt !== attempt) return;

      if (copied) {
        render('Copied', '#i-check');
        status.textContent = 'Copied to the clipboard.';
      } else {
        const range = document.createRange();
        range.selectNodeContents(code);
        const selection = document.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
        render('Copy failed', '#i-copy');
        status.textContent = 'The code is selected. Copy it with your keyboard.';
      }
      timeout = setTimeout(() => render('Copy', '#i-copy'), 2000);
    });
    button.hidden = false;
  }

  // The last heading that has reached `line`. At the end of the page the last sections can't
  // scroll that far, so the last one counts as read.
  function sectionBeingRead(headings, line, atEnd) {
    if (atEnd) return headings.at(-1);
    return headings.findLast((heading) => heading.getBoundingClientRect().top <= line);
  }

  // Marks that section's link in both contents lists. The docs home and a guide with a single
  // section have none.
  function setupSectionMarks() {
    const root = document.documentElement;
    const headings = [...document.querySelectorAll('.hd > [id]')];
    const lists = [...document.querySelectorAll('.toc')];
    if (!headings.length || !lists.length) return;
    let current;
    let queued = false;

    function mark() {
      queued = false;
      // Where a jump puts a heading, and a little below.
      const line = parseFloat(getComputedStyle(headings[0]).scrollMarginTop) + 12;
      const atEnd = scrollY > 0 && Math.ceil(scrollY + innerHeight) >= root.scrollHeight;
      const next = sectionBeingRead(headings, line, atEnd);
      if (next === current) return;
      current = next;
      for (const list of lists) {
        list.querySelector('[aria-current]')?.removeAttribute('aria-current');
        // Above the first section nothing is marked, and the list starts over.
        if (!next) list.closest('.rail, .menu').scrollTop = 0;
        const link = next && list.querySelector('a[href="#' + CSS.escape(next.id) + '"]');
        if (!link) continue;
        link.setAttribute('aria-current', 'true');
        keepVisible(link);
      }
    }

    addEventListener(
      'scroll',
      () => {
        if (!queued) requestAnimationFrame(mark);
        queued = true;
      },
      { passive: true },
    );
    mark();
  }

  if (typeof module !== 'undefined') {
    module.exports = { resolveTheme, nextTheme, setupPanels, setupCopy, sectionBeingRead };
    return;
  }

  setupTheme();
  setupPanels(document.querySelector('.docbar'));
  document.querySelectorAll('.block .copy').forEach(setupCopy);
  setupSectionMarks();
})();
