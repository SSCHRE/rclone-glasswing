(() => {
  const TYPES = [
    ["image", "i-image", ["jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp", "tif", "tiff", "svg", "raw", "cr2", "nef", "arw", "dng", "avif", "ico"]],
    ["video", "i-video", ["mp4", "mkv", "mov", "avi", "wmv", "webm", "m4v", "mpg", "mpeg", "flv", "3gp", "ts"]],
    ["audio", "i-music", ["mp3", "flac", "wav", "aac", "ogg", "m4a", "wma", "opus", "aiff"]],
    ["archive", "i-archive", ["zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst", "iso", "dmg", "cab"]],
    ["text", "i-file-text", ["txt", "md", "pdf", "doc", "docx", "rtf", "odt", "csv", "xls", "xlsx", "ppt", "pptx", "json", "xml", "yml", "yaml", "log", "ini", "conf", "html", "css", "js", "ts", "py", "rs", "go", "java", "c", "cpp", "h", "sh", "ps1"]],
  ];
  const typeByExtension = new Map();
  for (const [kind, icon, extensions] of TYPES) {
    for (const extension of extensions) {
      typeByExtension.set(extension, { kind, icon });
    }
  }

  const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });
  const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
  let lastId = 0;

  function nextId(prefix) {
    lastId += 1;
    return `${prefix}-${Date.now()}-${lastId}`;
  }

  function el(tag, className = "", text = "") {
    const created = document.createElement(tag);
    if (className) {
      created.className = className;
    }
    if (text) {
      created.textContent = text;
    }
    if (tag === "button") {
      created.type = "button";
    }
    return created;
  }

  function icon(id, className = "icon") {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", className);
    svg.setAttribute("aria-hidden", "true");
    const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
    use.setAttribute("href", `#${id}`);
    svg.append(use);
    return svg;
  }

  function formatBytes(bytes) {
    if (!Number.isFinite(bytes) || bytes < 0) {
      return "—";
    }
    const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let value = bytes;
    let unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024;
      unit += 1;
    }
    const digits = unit === 0 || value >= 100 ? 0 : value >= 10 ? 1 : 2;
    return `${value.toFixed(digits)} ${units[unit]}`;
  }

  function formatDate(value) {
    if (!value) {
      return "";
    }
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? "" : dateFormat.format(date);
  }

  function plural(count, word) {
    return `${count.toLocaleString()} ${word}${count === 1 ? "" : "s"}`;
  }

  function fileType(entry) {
    if (entry.isDir) {
      return { kind: "folder", icon: "i-folder" };
    }
    const dot = entry.name.lastIndexOf(".");
    const extension = dot > 0 ? entry.name.slice(dot + 1).toLowerCase() : "";
    return typeByExtension.get(extension) || { kind: "file", icon: "i-file" };
  }

  function keyOf(entry) {
    return entry.rel ?? entry.name;
  }

  function joinPath(path, name) {
    return path && name ? `${path}/${name}` : path || name;
  }

  function parentOf(path) {
    return path.split("/").slice(0, -1).join("/");
  }

  function baseOf(path) {
    return path.slice(path.lastIndexOf("/") + 1);
  }

  function location(remote, path = "") {
    return `${remote}:${path}`;
  }

  function isInside(path, folder) {
    return path === folder || !folder || path.startsWith(`${folder}/`);
  }

  function sameEntries(left, right) {
    return (
      left.length === right.length &&
      left.every((entry, index) => {
        const other = right[index];
        return (
          entry.name === other.name &&
          entry.isDir === other.isDir &&
          entry.size === other.size &&
          entry.modTime === other.modTime
        );
      })
    );
  }

  function renderCrumbs(container, { remote, path, encrypted = false, onOpen }) {
    const parts = path ? path.split("/") : [];
    const root = el("button", "browse-crumb browse-crumb-root");
    root.append(icon(encrypted ? "i-lock" : "i-cloud", "icon icon-sm"), document.createTextNode(remote || "No remote"));
    if (encrypted) {
      root.title = "Private vault: files here are encrypted before they leave this computer";
    }
    const crumbs = [root];
    root.addEventListener("click", () => onOpen(""));
    parts.forEach((part, index) => {
      const separator = el("span", "browse-crumb-sep");
      separator.append(icon("i-chevron-right", "icon icon-xs"));
      const crumb = el("button", "browse-crumb", part);
      crumb.title = part;
      crumb.addEventListener("click", () => onOpen(parts.slice(0, index + 1).join("/")));
      crumbs.push(separator, crumb);
    });
    const last = crumbs.at(-1);
    last.classList.add("is-current");
    last.setAttribute("aria-current", "page");
    container.replaceChildren(...crumbs);
    container.scrollLeft = container.scrollWidth;
  }

  function stepFocus(event, items) {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") {
      return false;
    }
    event.preventDefault();
    const index = items.indexOf(document.activeElement);
    const step = event.key === "ArrowDown" ? 1 : -1;
    const next = index < 0 && step < 0 ? items.length - 1 : (index + step + items.length) % items.length;
    items[next]?.focus();
    return true;
  }

  function placeMenu(menu, left, top) {
    const right = window.innerWidth - menu.offsetWidth - 8;
    const bottom = window.innerHeight - menu.offsetHeight - 8;
    menu.style.left = `${Math.max(8, Math.min(left, right))}px`;
    menu.style.top = `${Math.max(8, Math.min(top, bottom))}px`;
  }

  const cache = (() => {
    const KEY = "glasswing.browseCache.v1";
    const MAX_FOLDERS = 150;
    const MAX_ENTRIES = 200000;
    const MAX_PERSISTED_ENTRIES = 5000;
    let saveTimer = null;
    let total = 0;
    const folders = new Map();

    try {
      const saved = JSON.parse(localStorage.getItem(KEY) || "[]");
      for (const item of Array.isArray(saved) ? saved : []) {
        if (Array.isArray(item) && typeof item[0] === "string" && Array.isArray(item[1]?.entries)) {
          folders.set(item[0], { entries: item[1].entries, fetchedAt: Number(item[1].fetchedAt) || 0 });
          total += item[1].entries.length;
        }
      }
    } catch {
      folders.clear();
      total = 0;
    }

    function persist() {
      saveTimer = null;
      const kept = [...folders].filter(([, folder]) => folder.entries.length <= MAX_PERSISTED_ENTRIES);
      while (kept.length) {
        try {
          localStorage.setItem(KEY, JSON.stringify(kept));
          return;
        } catch {
          kept.splice(0, Math.ceil(kept.length / 2));
        }
      }
      try {
        localStorage.removeItem(KEY);
      } catch {}
    }

    function schedule() {
      clearTimeout(saveTimer);
      saveTimer = setTimeout(persist, 750);
    }

    function remove(name) {
      const folder = folders.get(name);
      if (folder) {
        total -= folder.entries.length;
        folders.delete(name);
      }
    }

    function get(remote, path) {
      const name = location(remote, path);
      const folder = folders.get(name);
      if (!folder) {
        return null;
      }
      folders.delete(name);
      folders.set(name, folder);
      return folder.entries;
    }

    function set(remote, path, entries) {
      const name = location(remote, path);
      remove(name);
      if (entries.length > MAX_ENTRIES) {
        schedule();
        return;
      }
      folders.set(name, { entries, fetchedAt: Date.now() });
      total += entries.length;
      while (folders.size > MAX_FOLDERS || total > MAX_ENTRIES) {
        remove(folders.keys().next().value);
      }
      schedule();
    }

    function drop(remote, path = "", { keepFolder = false } = {}) {
      const name = location(remote, path);
      const prefix = path ? `${name}/` : name;
      for (const existing of [...folders.keys()]) {
        if ((existing === name && !keepFolder) || (existing !== name && existing.startsWith(prefix))) {
          remove(existing);
        }
      }
      schedule();
    }

    function keepRemotes(remotes) {
      const known = new Set(remotes);
      for (const existing of [...folders.keys()]) {
        if (!known.has(existing.slice(0, existing.indexOf(":")))) {
          remove(existing);
        }
      }
      schedule();
    }

    function flush() {
      if (saveTimer) {
        clearTimeout(saveTimer);
        persist();
      }
    }

    window.addEventListener("pagehide", flush);
    window.addEventListener("beforeunload", flush);
    return { get, set, drop, keepRemotes };
  })();

  async function listFolder(remote, path) {
    const listing = await window.rcloneGui.listDir(nextId("list"), remote, path);
    cache.set(remote, listing.path, listing.entries);
    return listing.entries;
  }

  const usage = (() => {
    const MAX_AGE_MS = 5 * 60 * 1000;
    const known = new Map();
    const listeners = new Set();

    async function load(remote, { force = false } = {}) {
      const current = known.get(remote);
      if (current?.pending || (current && !force && Date.now() - current.at < MAX_AGE_MS)) {
        return;
      }
      known.set(remote, { ...current, pending: true });
      let result;
      try {
        result = { usage: await window.rcloneGui.remoteUsage(nextId("usage"), remote) };
      } catch (error) {
        result = { error: error.message };
      }
      known.set(remote, { ...result, at: Date.now() });
      for (const listener of listeners) {
        listener(remote);
      }
    }

    return { load, get: (remote) => known.get(remote), onChange: (listener) => listeners.add(listener) };
  })();

  window.BrowseKit = {
    baseOf,
    cache,
    collator,
    el,
    fileType,
    formatBytes,
    formatDate,
    icon,
    isInside,
    joinPath,
    keyOf,
    listFolder,
    location,
    nextId,
    parentOf,
    placeMenu,
    plural,
    renderCrumbs,
    sameEntries,
    stepFocus,
    usage,
  };
})();
