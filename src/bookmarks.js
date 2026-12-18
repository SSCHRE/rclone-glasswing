(() => {
  const { baseOf, el, icon, location, placeMenu, stepFocus } = window.BrowseKit;
  const STORE_KEY = "glasswing.bookmarks.v1";
  const menu = document.getElementById("bookmarks-menu");
  const listeners = new Set();
  let bookmarks = [];
  let open = null;

  try {
    const saved = JSON.parse(localStorage.getItem(STORE_KEY) || "[]");
    const seen = new Set();
    for (const item of Array.isArray(saved) ? saved : []) {
      if (typeof item?.remote === "string" && item.remote && typeof item.path === "string") {
        const key = location(item.remote, item.path);
        if (!seen.has(key)) {
          seen.add(key);
          bookmarks.push({ remote: item.remote, path: item.path });
        }
      }
    }
  } catch {
    bookmarks = [];
  }

  function indexOf(remote, path) {
    return bookmarks.findIndex((item) => item.remote === remote && item.path === path);
  }

  function changed() {
    try {
      localStorage.setItem(STORE_KEY, JSON.stringify(bookmarks));
    } catch {}
    for (const listener of listeners) {
      listener();
    }
  }

  function toggle(remote, path) {
    const index = indexOf(remote, path);
    if (index < 0) {
      bookmarks.unshift({ remote, path });
    } else {
      bookmarks.splice(index, 1);
    }
    window.Toast.show({
      key: "bookmark",
      title: index < 0 ? "Bookmarked" : "Bookmark removed",
      text: location(remote, path),
      duration: 2500,
    });
    changed();
  }

  function rows() {
    return [...menu.querySelectorAll(".bookmark-open")];
  }

  function render() {
    if (!bookmarks.length) {
      menu.replaceChildren(el("p", "bookmarks-empty", "No bookmarks yet. Press Ctrl+D or the star to add the folder you're in."));
      return;
    }
    menu.replaceChildren(
      ...bookmarks.map((bookmark) => {
        const { remote, path } = bookmark;
        const missing = !open.remotes.includes(remote);
        const row = el("div", "bookmark-row");
        const go = el("button", "bookmark-open");
        go.setAttribute("role", "menuitem");
        go.disabled = missing;
        go.title = missing ? "This remote isn't there anymore" : location(remote, path);
        go.append(icon("i-folder", "icon icon-sm"));
        const text = el("span", "bookmark-text");
        text.append(el("span", "bookmark-name", baseOf(path) || remote), el("span", "bookmark-path", location(remote, path)));
        go.append(text);
        go.addEventListener("click", () => {
          const { onOpen } = open;
          close();
          onOpen(remote, path);
        });
        const remove = el("button", "bookmark-remove");
        remove.title = "Remove bookmark";
        remove.setAttribute("aria-label", `Remove bookmark ${location(remote, path)}`);
        remove.append(icon("i-win-close", "icon icon-sm"));
        remove.addEventListener("click", () => removeAt(bookmarks.indexOf(bookmark)));
        row.append(go, remove);
        return row;
      }),
    );
  }

  function removeAt(index) {
    bookmarks.splice(index, 1);
    changed();
    render();
    (rows()[Math.min(index, bookmarks.length - 1)] || menu).focus();
  }

  function close({ restoreFocus = false } = {}) {
    if (!open) {
      return;
    }
    const { anchor } = open;
    open = null;
    menu.classList.add("hidden");
    anchor.setAttribute("aria-expanded", "false");
    if (restoreFocus) {
      anchor.focus();
    }
  }

  function toggleMenu(anchor, remotes, onOpen) {
    const same = open?.anchor === anchor;
    close();
    if (same) {
      return;
    }
    open = { anchor, remotes, onOpen };
    anchor.setAttribute("aria-expanded", "true");
    render();
    menu.classList.remove("hidden");
    const box = anchor.getBoundingClientRect();
    placeMenu(menu, box.right - menu.offsetWidth, box.bottom + 6);
    (menu.querySelector(".bookmark-open:not(:disabled)") || menu).focus({ preventScroll: true });
  }

  menu.addEventListener("keydown", (event) => {
    if (stepFocus(event, rows())) {
      return;
    }
    if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      event.stopPropagation();
      close({ restoreFocus: true });
    } else if (event.key === "Delete" && rows().includes(document.activeElement)) {
      event.preventDefault();
      event.stopPropagation();
      removeAt(rows().indexOf(document.activeElement));
    }
  });
  document.addEventListener("pointerdown", (event) => {
    if (open && !menu.contains(event.target) && !open.anchor.contains(event.target)) {
      close();
    }
  });
  window.addEventListener("resize", () => close());
  window.addEventListener("blur", () => close());

  window.Bookmarks = {
    close,
    toggle,
    toggleMenu,
    has: (remote, path) => indexOf(remote, path) >= 0,
    onChange: (listener) => listeners.add(listener),
  };
})();
