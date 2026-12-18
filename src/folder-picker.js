(() => {
  const { cache, collator, el, fileType, icon, isInside, joinPath, listFolder, parentOf, renderCrumbs, sameEntries, stepFocus } =
    window.BrowseKit;
  const $ = (id) => document.getElementById(id);
  const ui = {
    dialog: $("picker-dialog"),
    title: $("picker-title"),
    up: $("picker-up"),
    crumbs: $("picker-crumbs"),
    list: $("picker-list"),
    recent: $("picker-recent"),
    note: $("picker-note"),
    cancel: $("picker-cancel"),
    go: $("picker-go"),
  };
  const recent = new Map();
  let session = null;
  let token = 0;

  function blockedReason(path) {
    const { from, verb } = session;
    const paths = from.entries.map((entry, index) => ({ isDir: entry.isDir, path: joinPath(from.path, from.items[index].name) }));
    if (paths.some((item) => item.isDir && isInside(path, item.path))) {
      return `A folder can't ${verb.toLowerCase()} into itself.`;
    }
    if (paths.some((item) => parentOf(item.path) === path)) {
      return paths.length === 1 ? "It's already in this folder." : "Some of these are already in this folder.";
    }
    return "";
  }

  function message(text, retry = false) {
    const box = el("div", "picker-message", text);
    if (retry) {
      const button = el("button", "btn btn-ghost", "Try again");
      button.addEventListener("click", () => void open(session.path));
      box.append(button);
    }
    return box;
  }

  function folderRow(entry) {
    const path = joinPath(session.path, entry.name);
    const row = el("button", "picker-row type-folder");
    const tile = el("span", "browse-tile");
    tile.append(icon(fileType(entry).icon, "icon icon-sm"));
    row.append(tile, el("span", "picker-name", entry.name), icon("i-chevron-right", "icon icon-sm"));
    row.disabled = session.from.entries.some((item, index) => item.isDir && joinPath(session.from.path, session.from.items[index].name) === path);
    row.title = row.disabled ? "This is one of the items you picked" : entry.name;
    row.addEventListener("click", () => void open(path));
    return row;
  }

  function render({ entries = null, error = "" } = {}) {
    renderCrumbs(ui.crumbs, { remote: session.from.remote, path: session.path, onOpen: (path) => void open(path) });
    if (error) {
      ui.list.replaceChildren(message(error, true));
    } else if (!entries) {
      ui.list.replaceChildren(message("Loading folders…"));
    } else {
      const folders = entries.filter((entry) => entry.isDir).sort((left, right) => collator.compare(left.name, right.name));
      ui.list.replaceChildren(...(folders.length ? folders.map(folderRow) : [message("No folders in here.")]));
    }
    const reason = blockedReason(session.path);
    ui.note.textContent = reason;
    ui.go.disabled = Boolean(reason) || !entries;
    ui.up.disabled = !session.path;
    const last = recent.get(session.from.remote);
    const showRecent = last !== undefined && last !== session.path && !blockedReason(last);
    ui.recent.classList.toggle("hidden", !showRecent);
    ui.recent.textContent = showRecent ? `Last used: ${last || "top folder"}` : "";
  }

  async function open(path) {
    const id = ++token;
    const { remote } = session.from;
    session.path = path;
    const cached = cache.get(remote, path);
    render({ entries: cached });
    ui.list.scrollTop = 0;
    try {
      const entries = await listFolder(remote, path);
      if (id === token && (!cached || !sameEntries(cached, entries))) {
        render({ entries });
      }
    } catch (error) {
      if (id === token) {
        render({ error: error.message });
      }
    }
  }

  function show({ from, verb, onPick }) {
    session = { from, verb, onPick, path: from.path };
    const [entry] = from.entries;
    ui.title.textContent = `${verb} ${from.entries.length === 1 ? `"${entry.name}"` : `${from.entries.length} items`} to…`;
    ui.go.textContent = `${verb} here`;
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    ui.cancel.focus();
    void open(from.path);
  }

  function close() {
    token += 1;
    session = null;
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
  }

  ui.cancel.addEventListener("click", close);
  $("picker-backdrop").addEventListener("click", close);
  ui.up.addEventListener("click", () => void open(parentOf(session.path)));
  ui.recent.addEventListener("click", () => void open(recent.get(session.from.remote)));
  ui.go.addEventListener("click", () => {
    const { from, path, onPick } = session;
    recent.set(from.remote, path);
    close();
    onPick({ remote: from.remote, path });
  });
  ui.dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      close();
    } else {
      stepFocus(event, [...ui.list.querySelectorAll("button:not(:disabled)")]);
    }
  });

  window.FolderPicker = { show };
})();
