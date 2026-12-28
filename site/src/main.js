(() => {
  'use strict';

  function resolveTheme(stored, systemPrefersDark) {
    if (stored === 'light' || stored === 'dark') return stored;
    return systemPrefersDark ? 'dark' : 'light';
  }

  function nextTheme(current) {
    if (current === 'system') return 'light';
    if (current === 'light') return 'dark';
    return 'system';
  }

  // Clips are megabytes, so nothing loads until `whenVisible` says the still is on screen.
  function setupClip(button, motion, whenVisible) {
    const picture = button.ownerDocument.getElementById(button.getAttribute('aria-controls'));
    const source = picture.querySelector('source');
    const image = picture.querySelector('img');
    let playing = false;
    let seen = false;

    function render(action) {
      source.media = playing ? 'all' : 'not all';
      button.textContent = action;
      button.setAttribute('aria-label', action + ': ' + button.dataset.clipName);
    }

    function reset() {
      playing = seen && !motion.matches;
      button.hidden = !motion.matches;
      render('Play clip');
    }

    button.addEventListener('click', () => {
      playing = !playing;
      render(playing ? 'Show still' : 'Play clip');
    });
    image.addEventListener('error', () => {
      if (!playing) return;
      playing = false;
      render('Retry clip');
    });
    motion.addEventListener('change', reset);
    reset();
    whenVisible(picture, () => {
      seen = true;
      if (!motion.matches) reset();
    });
  }

  const easing = 'cubic-bezier(.22, 1, .36, 1)';
  const feedbackDuration = 150;

  function setupTheme() {
    const key = 'serv-site-theme';
    const system = matchMedia('(prefers-color-scheme: dark)');
    const button = document.querySelector('#theme-toggle');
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
      button.setAttribute('aria-label', 'Theme: ' + setting);
      button.title = 'Theme: ' + setting;
      button.querySelector('use').setAttribute('href', icons[setting]);
    }

    button.addEventListener('click', () => {
      setting = nextTheme(setting);
      try {
        localStorage.setItem(key, setting);
      } catch {
        // Keep the choice for the current visit.
      }
      render();
    });
    system.addEventListener('change', render);
    // Back can restore the page as it was left, with a theme that was changed on a docs page.
    addEventListener('pageshow', (event) => {
      if (!event.persisted) return;
      setting = storedSetting();
      render();
    });
    render();
    button.hidden = false;
  }

  if (typeof module !== 'undefined') {
    module.exports = { resolveTheme, nextTheme, setupTheme, setupClip, setupCopy };
    return;
  }

  const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');

  // Waits for the visitor's first move, scroll, tap or key. Without that the hero clip becomes the
  // page's largest paint, and someone who leaves at once has downloaded megabytes.
  function whenVisible(element, callback) {
    function watch() {
      if (!('IntersectionObserver' in window)) {
        callback();
        return;
      }
      const observer = new IntersectionObserver((entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        observer.disconnect();
        callback();
      });
      observer.observe(element);
    }
    const events = ['pointermove', 'pointerdown', 'scroll', 'keydown'];
    function start() {
      events.forEach((event) => window.removeEventListener(event, start));
      watch();
    }
    events.forEach((event) => window.addEventListener(event, start, { passive: true }));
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

  function setupCopy(button, motion) {
    const document = button.ownerDocument;
    const container = button.parentElement;
    const command = container.querySelector('code[data-copy]');
    const inList = container.tagName === 'LI';
    const label = button.querySelector('span');
    const graphic = button.querySelector('svg');
    const icon = graphic.querySelector('use');
    const status = document.querySelector('#copy-status');
    let timeout;
    let attempt = 0;
    let message;
    let animation;

    function render(text, glyph) {
      if (label.textContent === text) return;
      label.textContent = text;
      icon.setAttribute('href', glyph);
      animation?.cancel();
      if (!motion.matches) {
        animation = graphic.animate([{ transform: 'scale(.85)' }, { transform: 'none' }], {
          duration: feedbackDuration,
          easing,
        });
      }
    }

    function reset() {
      attempt += 1;
      clearTimeout(timeout);
      message?.remove();
      render('Copy', '#i-copy');
    }

    motion.addEventListener('change', () => animation?.cancel());
    button.addEventListener('click', async () => {
      const currentAttempt = ++attempt;
      clearTimeout(timeout);
      status.textContent = '';
      const copied = await copyText(command.dataset.copy, document);
      if (currentAttempt !== attempt) return;
      message?.remove();

      if (copied) {
        render('Copied', '#i-check');
        status.textContent = 'Command copied to the clipboard.';
        timeout = setTimeout(reset, 2000);
        return;
      }

      const range = document.createRange();
      range.selectNodeContents(command);
      const selection = document.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      message = document.createElement(inList ? 'span' : 'p');
      message.className = 'copy-message';
      message.textContent = 'The command is selected. Copy it with your keyboard.';
      if (inList) {
        command.parentElement.append(message);
      } else {
        container.after(message);
      }
      render('Copy failed', '#i-copy');
      status.textContent = message.textContent;
    });
    button.hidden = false;
    return reset;
  }

  function setupInstallTabs(resetCopy) {
    const group = document.querySelector('.install-tabs');
    const tabs = [...group.querySelectorAll('.tab')];
    const panel = document.querySelector('#install-command');
    const command = panel.querySelector(':scope > code');
    const hints = panel.querySelectorAll('.then');
    const sources = tabs.map((tab) => document.querySelector(tab.hash + ' code[data-copy]'));
    let active = 0;

    function select(index) {
      tabs[active].classList.remove('on');
      tabs[active].setAttribute('aria-selected', 'false');
      tabs[active].tabIndex = -1;

      const tab = tabs[index];
      tab.classList.add('on');
      tab.setAttribute('aria-selected', 'true');
      tab.tabIndex = 0;
      panel.setAttribute('aria-labelledby', tab.id);
      if (index === active) return;
      active = index;

      const source = sources[index].cloneNode(true);
      command.replaceChildren(...source.childNodes);
      command.dataset.copy = source.dataset.copy;
      const docker = tab.hash === '#install-docker';
      hints[0].hidden = docker;
      hints[1].hidden = !docker;
      resetCopy();
    }

    group.setAttribute('role', 'tablist');
    group.setAttribute('aria-label', 'Install with');
    panel.setAttribute('role', 'tabpanel');
    tabs.forEach((tab, index) => {
      tab.id = tab.hash.slice(1) + '-tab';
      tab.setAttribute('role', 'tab');
      tab.setAttribute('aria-controls', panel.id);
      tab.setAttribute('aria-selected', 'false');
      tab.tabIndex = -1;
      tab.addEventListener('click', (event) => {
        event.preventDefault();
        select(index);
      });
      tab.addEventListener('keydown', (event) => {
        const destinations = {
          ArrowLeft: (index + tabs.length - 1) % tabs.length,
          ArrowRight: (index + 1) % tabs.length,
          Home: 0,
          End: tabs.length - 1,
          ' ': index,
        };
        if (!Object.hasOwn(destinations, event.key)) return;
        event.preventDefault();
        const destination = destinations[event.key];
        select(destination);
        tabs[destination].focus();
      });
    });
    select(0);

    document.querySelector('.htabs .more-link').addEventListener('click', () => {
      document.querySelector('#more-ways').open = true;
    });
  }

  function setupViewers() {
    const grid = document.querySelector('.vgrid');
    const captures = document.querySelector('.viewer-captures');
    const filter = grid.querySelector('.filter');
    const input = filter.querySelector('input');
    const empty = grid.querySelector('.no-match');
    const files = [...grid.querySelectorAll('.row')].map((row) => {
      const preview = document.getElementById(row.hash.slice(1));
      const name = row.querySelector('.rn > code').textContent;
      const kind = row.querySelector('.rc > b').textContent;
      return {
        row,
        item: row.parentElement,
        preview,
        shot: preview.querySelector('img'),
        terms: (name + ' ' + kind).toLowerCase(),
      };
    });
    const mobile = matchMedia('(max-width: 760px)');
    const first = files[0];
    let selected = first;
    let current = files.find(({ row }) => row.hash === location.hash) ?? first;
    let request = 0;
    let wipe;

    function placePreview() {
      const parent = mobile.matches && !current.item.hidden ? current.item : grid;
      if (current.preview.parentElement !== parent) parent.append(current.preview);
    }

    function highlight(file, motion) {
      grid.classList.toggle('selection-motion', motion && !reducedMotion.matches);
      selected.row.classList.remove('sel');
      file.row.classList.add('sel');
      selected = file;
    }

    function reveal(shot, previous) {
      wipe?.cancel();
      const start = mobile.matches ? 'inset(0 0 100% 0)' : 'inset(0 100% 0 0)';
      let underlay;
      if (previous) {
        underlay = previous.cloneNode();
        underlay.alt = '';
        shot.before(underlay);
      }
      wipe = shot.animate([{ clipPath: start }, { clipPath: 'inset(0)' }], {
        duration: 320,
        easing,
      });
      wipe.onfinish = wipe.oncancel = () => underlay?.remove();
    }

    async function open(file, motion) {
      const opening = ++request;
      highlight(file, motion);
      if (file === current) {
        placePreview();
        return;
      }

      if (motion && !reducedMotion.matches) {
        file.shot.loading = 'eager';
        const selectionTime = new Promise((resolve) => setTimeout(resolve, feedbackDuration));
        await Promise.all([selectionTime, file.shot.decode().catch(() => {})]);
        if (opening !== request) return;
      }

      const previous = current.shot;
      wipe?.cancel();
      current.row.removeAttribute('aria-current');
      captures.append(current.preview);
      current = file;
      current.row.setAttribute('aria-current', 'true');
      placePreview();
      if (motion && !reducedMotion.matches) reveal(current.shot, previous);
    }

    function filterFiles() {
      wipe?.cancel();
      const query = input.value.trim();
      const terms = query.toLowerCase().split(/\s+/);
      for (const file of files) {
        file.item.hidden = !terms.every((term) => file.terms.includes(term));
      }
      const match = files.find(({ item }) => !item.hidden);
      empty.hidden = Boolean(match);
      empty.textContent = match ? '' : 'No viewer matches “' + query + '”. Fonts, zip archives and HTML have viewers too.';
      if (match) {
        open(match, false);
      } else {
        request += 1;
        placePreview();
      }
    }

    for (const file of files) {
      file.row.addEventListener('click', (event) => {
        if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
        event.preventDefault();
        open(file, true);
      });
      file.row.addEventListener('keydown', (event) => {
        if (event.key !== 'ArrowUp' && event.key !== 'ArrowDown') return;
        event.preventDefault();
        const visible = files.filter(({ item }) => !item.hidden);
        const step = event.key === 'ArrowDown' ? 1 : -1;
        const next = visible[(visible.indexOf(file) + step + visible.length) % visible.length];
        highlight(next, true);
        next.row.focus();
      });
    }

    input.addEventListener('input', filterFiles);
    input.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape' || !input.value) return;
      event.preventDefault();
      input.value = '';
      filterFiles();
    });
    grid.addEventListener('keydown', (event) => {
      if (event.key !== '/' || event.target === input || event.ctrlKey || event.metaKey || event.altKey) return;
      event.preventDefault();
      input.focus();
    });

    highlight(current, false);
    current.row.setAttribute('aria-current', 'true');
    placePreview();
    if (current !== first) captures.append(first.preview);
    captures.hidden = true;
    filter.hidden = false;
    mobile.addEventListener('change', () => {
      wipe?.cancel();
      placePreview();
    });
    reducedMotion.addEventListener('change', () => wipe?.cancel());

    if (!reducedMotion.matches && current === first && 'IntersectionObserver' in window) {
      const observer = new IntersectionObserver(async ([entry]) => {
        if (!entry.isIntersecting) return;
        observer.disconnect();
        await first.shot.decode().catch(() => {});
        if (!request && !reducedMotion.matches) reveal(first.shot);
      });
      observer.observe(first.shot);
    }
  }

  setupTheme();
  const primaryCopy = document.querySelector('.hcmd .copy');
  setupInstallTabs(setupCopy(primaryCopy, reducedMotion));
  document.querySelectorAll('.copy.ghost').forEach((button) => setupCopy(button, reducedMotion));
  document.querySelectorAll('.clip-control').forEach((button) => setupClip(button, reducedMotion, whenVisible));
  setupViewers();
})();
