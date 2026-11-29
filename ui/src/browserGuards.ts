// Suppress browser behaviors (reload, find, print, zoom, context menu, ...) inside WebView2
// so the app feels like a native window. Handlers only call preventDefault and never
// stopPropagation, so app-level handlers (useHistory, VirtualList Ctrl+C, ...) still run.

export interface ShortcutKey {
  key: string;
  code?: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  metaKey?: boolean;
}

/** Returns true when the key combination is a browser shortcut that should be blocked. */
export function isBrowserShortcut(e: ShortcutKey, opts: { dev: boolean; editable: boolean }): boolean {
  const k = e.key.length === 1 ? e.key.toLowerCase() : e.key;
  const ctrl = e.ctrlKey || !!e.metaKey;

  // Never block Alt+F4 (window close).
  if (e.altKey && k === "F4") return false;

  // Function keys.
  if (k === "F5") return !opts.dev;
  if (k === "F3" || k === "F6" || k === "F7" || k === "F12") return true;

  // Navigation keys (Alt+Left/Right is also handled by useHistory, which still receives the event).
  if (k === "BrowserBack" || k === "BrowserForward") return true;
  if (e.altKey && !ctrl && (k === "ArrowLeft" || k === "ArrowRight" || k === "Home")) return true;
  if (e.altKey && !ctrl && k === "d") return true;

  if (!ctrl) return false;

  // Zoom (Ctrl + =, +, -, 0, numpad +/-).
  if (k === "=" || k === "+" || k === "-" || k === "0" || e.code === "NumpadAdd" || e.code === "NumpadSubtract") return true;

  if (e.shiftKey) {
    // Ctrl+Shift+R (hard reload), I/J/C (devtools), O/B (bookmarks), Delete (clear data).
    if (k === "r") return true;
    return k === "i" || k === "j" || k === "c" || k === "o" || k === "b" || k === "Delete";
  }

  // Ctrl+R reload is allowed in dev only. Ctrl+C/V/X/Z/Y/A are never blocked.
  if (k === "r") return !opts.dev;
  return "pfgsontujhdl".includes(k) && k.length === 1;
}

function isEditable(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  return t.isContentEditable || t.closest("input, textarea, select, [contenteditable='true']") !== null;
}

let installed = false;

export function installBrowserGuards(): void {
  if (installed) return;
  installed = true;
  const dev = import.meta.env.DEV;
  const opt = { capture: true } as const;

  window.addEventListener(
    "keydown",
    (e) => {
      if (isBrowserShortcut(e, { dev, editable: isEditable(e.target) })) e.preventDefault();
    },
    opt,
  );

  window.addEventListener(
    "contextmenu",
    (e) => {
      if (isEditable(e.target)) return;
      if ((window.getSelection()?.toString() ?? "") !== "") return;
      e.preventDefault();
    },
    opt,
  );

  // Ctrl+wheel zoom.
  window.addEventListener(
    "wheel",
    (e) => {
      if (e.ctrlKey) e.preventDefault();
    },
    { passive: false, capture: true },
  );

  // Middle click (autoscroll / open in new window) and mouse back/forward buttons.
  const blockButtons = (e: MouseEvent) => {
    if (e.button === 1 || e.button === 3 || e.button === 4) e.preventDefault();
  };
  window.addEventListener("mousedown", blockButtons, opt);
  window.addEventListener("mouseup", blockButtons, opt);
  window.addEventListener("auxclick", blockButtons, opt);

  // HTML5 drag and drop is unused; keep text inside inputs draggable.
  window.addEventListener(
    "dragstart",
    (e) => {
      if (e.target instanceof HTMLElement && e.target.closest("input, textarea")) return;
      e.preventDefault();
    },
    opt,
  );
}
