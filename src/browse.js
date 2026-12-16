(() => {
  const STORE_KEY = "glasswing.browse";
  const $ = (id) => document.getElementById(id);

  const ui = {
    view: $("browse-view"),
    remote: $("browse-remote"),
    up: $("browse-up"),
    refresh: $("browse-refresh"),
    crumbs: $("browse-crumbs"),
    table: $("browse-table"),
    scroll: $("browse-scroll"),
    list: $("browse-list"),
    state: $("browse-state"),
    stateIcon: $("browse-state-icon"),
    stateTitle: $("browse-state-title"),
    stateText: $("browse-state-text"),
    retry: $("browse-retry"),
    drop: $("browse-drop"),
    dropTarget: $("browse-drop-target"),
    transfer: $("browse-transfer"),
    transferIcon: $("transfer-icon"),
    transferTitle: $("transfer-title"),
    transferPercent: $("transfer-percent"),
    transferBar: $("transfer-bar"),
    transferMeta: $("transfer-meta"),
    transferCancel: $("transfer-cancel"),
    transferOpen: $("transfer-open"),
    transferDismiss: $("transfer-dismiss"),
    selection: $("browse-selection"),
    status: $("browse-status"),
    upload: $("browse-upload"),
    uploadMenu: $("browse-upload-menu"),
    download: $("browse-download"),
    downloadLabel: $("browse-download-label"),
    context: $("browse-context"),
    dialog: $("browse-dialog"),
    dialogForm: $("browse-dialog-form"),
    dialogTitle: $("browse-dialog-title"),
    dialogText: $("browse-dialog-text"),
    dialogInput: $("browse-dialog-input"),
    dialogError: $("browse-dialog-error"),
    dialogCancel: $("browse-dialog-cancel"),
    dialogGo: $("browse-dialog-go"),
  };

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

  const state = {
    visible: false,
    started: false,
    remotes: [],
    remote: "",
    path: "",
    entries: [],
    selected: new Set(),
    anchor: -1,
    focus: -1,
    loading: false,
    updating: false,
    token: 0,
    transfer: null,
    error: false,
    edit: null,
  };

  function bridge() {
    return window.rcloneGui;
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

    function key(remote, path) {
      return `${remote}:${path}`;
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
      const name = key(remote, path);
      const folder = folders.get(name);
      if (!folder) {
        return null;
      }
      folders.delete(name);
      folders.set(name, folder);
      return folder.entries;
    }

    function set(remote, path, entries) {
      const name = key(remote, path);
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
      const name = key(remote, path);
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

    return { get, set, drop, keepRemotes, flush };
  })();

  function sameEntries(left, right) {
    if (left.length !== right.length) {
      return false;
    }
    return left.every((entry, index) => {
      const other = right[index];
      return (
        entry.name === other.name &&
        entry.isDir === other.isDir &&
        entry.size === other.size &&
        entry.modTime === other.modTime
      );
    });
  }

  function saveLocation() {
    try {
      localStorage.setItem(STORE_KEY, JSON.stringify({ remote: state.remote, path: state.path }));
    } catch {}
  }

  function savedLocation() {
    try {
      const saved = JSON.parse(localStorage.getItem(STORE_KEY) || "{}");
      return { remote: String(saved.remote || ""), path: String(saved.path || "") };
    } catch {
      return { remote: "", path: "" };
    }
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

  function formatDuration(seconds) {
    if (!Number.isFinite(seconds) || seconds < 0) {
      return "";
    }
    const rounded = Math.round(seconds);
    if (rounded < 60) {
      return `${rounded}s`;
    }
    const minutes = Math.floor(rounded / 60);
    if (minutes < 60) {
      return `${minutes}m ${String(rounded % 60).padStart(2, "0")}s`;
    }
    return `${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, "0")}m`;
  }

  function formatDate(value) {
    if (!value) {
      return "";
    }
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? "" : dateFormat.format(date);
  }

  function plural(count, word) {
    return `${count} ${word}${count === 1 ? "" : "s"}`;
  }

  function fileType(entry) {
    if (entry.isDir) {
      return { kind: "folder", icon: "i-folder" };
    }
    const dot = entry.name.lastIndexOf(".");
    const extension = dot > 0 ? entry.name.slice(dot + 1).toLowerCase() : "";
    return typeByExtension.get(extension) || { kind: "file", icon: "i-file" };
  }

  function location(path = state.path) {
    return path ? `${state.remote}:${path}` : `${state.remote}:`;
  }

  function svgIcon(id, className = "icon") {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", className);
    svg.setAttribute("aria-hidden", "true");
    const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
    use.setAttribute("href", `#${id}`);
    svg.append(use);
    return svg;
  }

  function showState({ icon, title, text = "", action = null, error = false }) {
    ui.list.replaceChildren();
    state.error = error;
    ui.state.classList.remove("hidden");
    ui.state.classList.toggle("is-error", error);
    ui.state.classList.toggle("is-loading", icon === "loading");
    ui.stateIcon.setAttribute("href", `#${icon === "loading" ? "i-refresh" : icon}`);
    ui.stateTitle.textContent = title;
    ui.stateText.textContent = text;
    ui.retry.classList.toggle("hidden", !action);
    if (action) {
      ui.retry.lastChild.textContent = ` ${action.label}`;
      ui.retry.onclick = action.run;
    }
  }

  function hideState() {
    state.error = false;
    ui.state.classList.add("hidden");
    ui.state.classList.remove("is-loading");
  }

  function renderCrumbs() {
    const parts = state.path ? state.path.split("/") : [];
    const crumbs = [];
    const root = document.createElement("button");
    root.type = "button";
    root.className = "browse-crumb browse-crumb-root";
    root.append(svgIcon("i-cloud", "icon icon-sm"), document.createTextNode(state.remote || "No remote"));
    root.dataset.path = "";
    crumbs.push(root);
    parts.forEach((part, index) => {
      const separator = document.createElement("span");
      separator.className = "browse-crumb-sep";
      separator.append(svgIcon("i-chevron-right", "icon icon-xs"));
      const crumb = document.createElement("button");
      crumb.type = "button";
      crumb.className = "browse-crumb";
      crumb.textContent = part;
      crumb.title = part;
      crumb.dataset.path = parts.slice(0, index + 1).join("/");
      crumbs.push(separator, crumb);
    });
    const last = crumbs[crumbs.length - 1];
    last.classList.add("is-current");
    last.setAttribute("aria-current", "page");
    ui.crumbs.replaceChildren(...crumbs);
    ui.crumbs.scrollLeft = ui.crumbs.scrollWidth;
    ui.up.disabled = !state.remote || !state.path;
    ui.refresh.disabled = !state.remote;
  }

  function createRow(entry, index) {
    const type = fileType(entry);
    const row = document.createElement("li");
    row.className = `browse-row type-${type.kind}`;
    row.setAttribute("role", "option");
    row.dataset.index = String(index);
    row.title = entry.isDir ? `${entry.name} — double-click to open` : entry.name;

    const tile = document.createElement("span");
    tile.className = "browse-tile";
    tile.append(svgIcon(type.icon, "icon icon-sm"));

    const name = document.createElement("span");
    name.className = "browse-name";
    name.textContent = entry.name;

    const size = document.createElement("span");
    size.className = "browse-col-size";
    size.textContent = entry.isDir ? "—" : formatBytes(entry.size ?? NaN);

    const modified = document.createElement("span");
    modified.className = "browse-modified";
    modified.textContent = formatDate(entry.modTime);

    row.append(tile, name, size, modified);
    return row;
  }

  function renderList() {
    if (!state.entries.length) {
      showState({ icon: "i-folder", title: "This folder is empty", text: "Upload files or drop them here to add some." });
      return;
    }
    hideState();
    const fragment = document.createDocumentFragment();
    state.entries.forEach((entry, index) => fragment.append(createRow(entry, index)));
    ui.list.replaceChildren(fragment);
    syncSelection();
  }

  function rows() {
    return ui.list.children;
  }

  function syncSelection() {
    const list = rows();
    for (let index = 0; index < list.length; index += 1) {
      const row = list[index];
      const selected = state.selected.has(state.entries[index]?.name);
      row.classList.toggle("is-selected", selected);
      row.setAttribute("aria-selected", String(selected));
      row.classList.toggle("is-focus", index === state.focus);
    }
    renderFooter();
  }

  function selectedEntries() {
    return state.entries.filter((entry) => state.selected.has(entry.name));
  }

  function renderFooter() {
    const selected = selectedEntries();
    const transferring = Boolean(state.transfer && state.transfer.running);
    let status = "";
    if (state.remote && !state.error) {
      if (state.loading) {
        status = "Loading…";
      } else {
        status = plural(state.entries.length, "item");
        if (state.updating) {
          status += " · updating…";
        }
      }
    }
    ui.status.textContent = status;
    ui.status.classList.toggle("is-visible", Boolean(status));
    if (!state.remote || state.error) {
      ui.selection.textContent = "";
    } else if (selected.length) {
      const files = selected.filter((entry) => !entry.isDir);
      const folders = selected.length - files.length;
      const bytes = files.reduce((sum, entry) => sum + (entry.size || 0), 0);
      const parts = [];
      if (files.length) {
        parts.push(`${plural(files.length, "file")} · ${formatBytes(bytes)}`);
      }
      if (folders) {
        parts.push(plural(folders, "folder"));
      }
      ui.selection.replaceChildren();
      const strong = document.createElement("strong");
      strong.textContent = `${selected.length} selected`;
      ui.selection.append(strong, document.createTextNode(` · ${parts.join(" + ")}`));
    } else {
      ui.selection.textContent = "Nothing selected";
    }
    ui.download.disabled = !selected.length || transferring;
    ui.downloadLabel.textContent = selected.length > 1 ? `Download ${selected.length}` : "Download";
    ui.upload.disabled = !state.remote || transferring;
  }

  function showListing(path, entries, { resetScroll = false, select = "" } = {}) {
    const focusName = state.entries[state.focus]?.name;
    const anchorName = state.entries[state.anchor]?.name;
    state.path = path;
    state.entries = entries;
    const names = new Set(entries.map((entry) => entry.name));
    for (const name of state.selected) {
      if (!names.has(name)) {
        state.selected.delete(name);
      }
    }
    state.focus = focusName === undefined ? -1 : entries.findIndex((entry) => entry.name === focusName);
    state.anchor = anchorName === undefined ? -1 : entries.findIndex((entry) => entry.name === anchorName);
    saveLocation();
    renderCrumbs();
    renderList();
    if (resetScroll) {
      ui.scroll.scrollTop = 0;
    }
    const selectIndex = select ? entries.findIndex((entry) => entry.name === select) : -1;
    if (selectIndex >= 0) {
      selectOnly(selectIndex);
      rows()[selectIndex]?.scrollIntoView({ block: "nearest" });
    }
  }

  async function open(remote, path = "", { keepSelection = false, select = "" } = {}) {
    if (!remote) {
      return;
    }
    const token = ++state.token;
    const sameFolder = remote === state.remote && path === state.path;
    state.remote = remote;
    state.path = path;
    if (!keepSelection || !sameFolder) {
      state.selected.clear();
      state.anchor = -1;
      state.focus = -1;
    }
    ui.remote.value = remote;
    const cached = cache.get(remote, path);
    if (cached) {
      state.loading = false;
      showListing(path, cached, { resetScroll: !sameFolder, select });
    } else {
      state.loading = true;
      renderCrumbs();
    }
    state.updating = true;
    renderFooter();
    ui.refresh.classList.add("is-spinning");
    const slow = setTimeout(() => {
      if (token === state.token && state.loading) {
        showState({ icon: "loading", title: "Loading…", text: location() });
      }
    }, 180);
    try {
      const listing = await bridge().listDir(remote, path);
      cache.set(remote, listing.path, listing.entries);
      if (listing.path !== path) {
        cache.drop(remote, path);
      }
      if (token !== state.token) {
        return;
      }
      if (!cached || listing.path !== path || !sameEntries(cached, listing.entries)) {
        showListing(listing.path, listing.entries, {
          resetScroll: !sameFolder && !cached,
          select: cached ? "" : select,
        });
      }
    } catch (error) {
      cache.drop(remote, path);
      if (token !== state.token) {
        return;
      }
      state.entries = [];
      showState({
        icon: "i-cloud",
        title: `Couldn't open ${location()}`,
        text: error.message || "rclone returned an error.",
        action: { label: "Try again", run: () => open(state.remote, state.path) },
        error: true,
      });
    } finally {
      clearTimeout(slow);
      if (token === state.token) {
        state.loading = false;
        state.updating = false;
        ui.refresh.classList.remove("is-spinning");
        renderFooter();
      }
    }
  }

  function goUp() {
    if (!state.path) {
      return;
    }
    const parts = state.path.split("/");
    const left = parts.pop();
    void open(state.remote, parts.join("/"), { select: left });
  }

  function openEntry(index) {
    const entry = state.entries[index];
    if (entry?.isDir) {
      open(state.remote, state.path ? `${state.path}/${entry.name}` : entry.name);
    }
  }

  function selectOnly(index) {
    state.selected = new Set(state.entries[index] ? [state.entries[index].name] : []);
    state.anchor = index;
    state.focus = index;
    syncSelection();
  }

  function selectRange(from, to, additive) {
    const [start, end] = from <= to ? [from, to] : [to, from];
    if (!additive) {
      state.selected.clear();
    }
    for (let index = start; index <= end; index += 1) {
      state.selected.add(state.entries[index].name);
    }
    state.focus = to;
    syncSelection();
  }

  function onRowClick(event) {
    const row = event.target.closest(".browse-row");
    if (!row) {
      if (event.target === ui.list || event.target === ui.scroll) {
        state.selected.clear();
        syncSelection();
      }
      return;
    }
    const index = Number(row.dataset.index);
    const name = state.entries[index].name;
    if (event.shiftKey && state.anchor >= 0) {
      selectRange(state.anchor, index, event.ctrlKey);
    } else if (event.ctrlKey) {
      if (state.selected.has(name)) {
        state.selected.delete(name);
      } else {
        state.selected.add(name);
      }
      state.anchor = index;
      state.focus = index;
      syncSelection();
    } else {
      selectOnly(index);
    }
    ui.list.focus({ preventScroll: true });
  }

  function moveFocus(step, extend) {
    if (!state.entries.length) {
      return;
    }
    const current = state.focus < 0 ? (step > 0 ? -1 : state.entries.length) : state.focus;
    const next = Math.max(0, Math.min(state.entries.length - 1, current + step));
    if (extend) {
      if (state.anchor < 0) {
        state.anchor = Math.max(0, current);
      }
      selectRange(state.anchor, next, false);
    } else {
      selectOnly(next);
    }
    rows()[next]?.scrollIntoView({ block: "nearest" });
  }

  function closeContext() {
    ui.context.classList.add("hidden");
  }

  function onContextMenu(event) {
    if (!state.remote || state.error || state.loading) {
      return;
    }
    setUploadMenu(false);
    let row = event.target.closest(".browse-row");
    let { clientX, clientY } = event;
    if (event.target === ui.list && event.button !== 2 && state.focus >= 0) {
      row = rows()[state.focus];
      const box = row.getBoundingClientRect();
      clientX = box.left + 60;
      clientY = box.top + box.height / 2;
    }
    if (row) {
      const index = Number(row.dataset.index);
      if (!state.selected.has(state.entries[index].name)) {
        selectOnly(index);
      }
    } else {
      state.selected.clear();
      syncSelection();
    }

    const selected = selectedEntries();
    const single = selected.length === 1;
    const transferring = Boolean(state.transfer?.running);
    const show = {
      open: single && selected[0].isDir,
      download: selected.length > 0,
      rename: single,
      delete: selected.length > 0,
      "upload-files": true,
      "upload-folder": true,
      refresh: !selected.length,
    };
    for (const button of ui.context.querySelectorAll("[data-action]")) {
      const { action } = button.dataset;
      button.classList.toggle("hidden", !show[action]);
      button.disabled = transferring && action !== "open" && action !== "refresh";
    }
    ui.context.querySelector(".browse-context-divider").classList.toggle("hidden", !selected.length);

    ui.context.classList.remove("hidden");
    const left = Math.min(clientX, window.innerWidth - ui.context.offsetWidth - 8);
    const top = Math.min(clientY, window.innerHeight - ui.context.offsetHeight - 8);
    ui.context.style.left = `${Math.max(8, left)}px`;
    ui.context.style.top = `${Math.max(8, top)}px`;
    ui.context.querySelector("button:not(.hidden):not(:disabled)")?.focus({ preventScroll: true });
  }

  function runAction(action) {
    closeContext();
    ui.list.focus({ preventScroll: true });
    const actions = {
      open: () => openEntry(state.entries.findIndex((entry) => state.selected.has(entry.name))),
      download,
      rename: askRename,
      delete: askDelete,
      "upload-files": () => pickAndUpload("files"),
      "upload-folder": () => pickAndUpload("folder"),
      refresh: () => open(state.remote, state.path, { keepSelection: true }),
    };
    void actions[action]();
  }

  function showDialog(edit) {
    state.edit = { remote: state.remote, path: state.path, busy: false, ...edit };
    const renaming = edit.kind === "rename";
    ui.dialogInput.classList.toggle("hidden", !renaming);
    ui.dialogForm.classList.toggle("error", !renaming);
    ui.dialogGo.classList.toggle("btn-run", renaming);
    ui.dialogGo.classList.toggle("btn-danger-solid", !renaming);
    ui.dialogTitle.textContent = edit.title;
    ui.dialogText.textContent = edit.text || "";
    renderDialog();
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
  }

  function renderDialog(error = "") {
    const { kind, busy } = state.edit;
    const labels = kind === "rename" ? ["Rename", "Renaming…"] : ["Delete", "Deleting…"];
    ui.dialogGo.textContent = labels[busy ? 1 : 0];
    ui.dialogGo.disabled = busy;
    ui.dialogCancel.disabled = busy;
    ui.dialogInput.disabled = busy;
    ui.dialogError.textContent = error;
    ui.dialogError.classList.toggle("hidden", !error);
  }

  function closeDialog() {
    if (!state.edit || state.edit.busy) {
      return;
    }
    state.edit = null;
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
    ui.list.focus({ preventScroll: true });
  }

  function askDelete() {
    const items = selectedEntries().map(({ name, isDir }) => ({ name, isDir }));
    if (!items.length || state.transfer?.running) {
      return;
    }
    const folders = items.some((item) => item.isDir);
    const contents = folders ? `Everything inside ${items.length === 1 ? "it" : "the folders"} goes too. ` : "";
    showDialog({
      kind: "delete",
      items,
      title: items.length === 1 ? `Delete "${items[0].name}"?` : `Delete ${items.length} items?`,
      text: `${contents}Most remotes don't have a recycle bin, so this usually can't be undone.`,
    });
    ui.dialogCancel.focus();
  }

  function askRename() {
    const [entry, ...others] = selectedEntries();
    if (!entry || others.length || state.transfer?.running) {
      return;
    }
    showDialog({ kind: "rename", name: entry.name, isDir: entry.isDir, title: `Rename ${entry.isDir ? "folder" : "file"}` });
    ui.dialogInput.value = entry.name;
    ui.dialogInput.focus();
    const dot = entry.isDir ? -1 : entry.name.lastIndexOf(".");
    ui.dialogInput.setSelectionRange(0, dot > 0 ? dot : entry.name.length);
  }

  function applyEdit(edit, entries, gone, select = "") {
    for (const item of gone) {
      cache.drop(edit.remote, edit.path ? `${edit.path}/${item}` : item);
    }
    cache.set(edit.remote, edit.path, entries);
    void open(edit.remote, edit.path, { keepSelection: true, select });
  }

  async function submitDelete(edit) {
    const result = await bridge().deleteEntries(edit.remote, edit.path, edit.items);
    const gone = new Set(result.deleted);
    edit.items = edit.items.filter((item) => !gone.has(item.name));
    applyEdit(edit, state.entries.filter((entry) => !gone.has(entry.name)), result.deleted);
    if (result.error) {
      throw new Error(result.error);
    }
  }

  async function submitRename(edit) {
    const newName = ui.dialogInput.value.trim();
    if (newName === edit.name) {
      return;
    }
    if (!newName || /[\\/]/.test(newName)) {
      throw new Error("A name can't be empty or contain / or \\.");
    }
    await bridge().renameEntry(edit.remote, edit.path, edit.name, newName);
    const entries = state.entries
      .map((entry) => (entry.name === edit.name ? { ...entry, name: newName } : entry))
      .sort(
        (left, right) =>
          Number(right.isDir) - Number(left.isDir) || left.name.toLowerCase().localeCompare(right.name.toLowerCase()),
      );
    applyEdit(edit, entries, [edit.name], newName);
  }

  async function submitDialog(event) {
    event.preventDefault();
    const { edit } = state;
    if (!edit || edit.busy) {
      return;
    }
    edit.busy = true;
    renderDialog();
    try {
      await (edit.kind === "rename" ? submitRename(edit) : submitDelete(edit));
      edit.busy = false;
      closeDialog();
    } catch (error) {
      edit.busy = false;
      renderDialog(error.message);
      (edit.kind === "rename" ? ui.dialogInput : ui.dialogCancel).focus();
    }
  }

  function onListKeydown(event) {
    if (event.key === "Delete") {
      event.preventDefault();
      askDelete();
      return;
    }
    if (event.key === "F2") {
      event.preventDefault();
      askRename();
      return;
    }
    const page = Math.max(1, Math.floor(ui.scroll.clientHeight / 44) - 1);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      moveFocus(event.key === "ArrowDown" ? 1 : -1, event.shiftKey);
    } else if (event.key === "PageDown" || event.key === "PageUp") {
      event.preventDefault();
      moveFocus(event.key === "PageDown" ? page : -page, event.shiftKey);
    } else if (event.key === "Home" || event.key === "End") {
      event.preventDefault();
      moveFocus(event.key === "Home" ? -state.entries.length : state.entries.length, event.shiftKey);
    } else if (event.key === "Enter") {
      event.preventDefault();
      openEntry(state.focus);
    } else if (event.key === "a" && event.ctrlKey) {
      event.preventDefault();
      state.selected = new Set(state.entries.map((entry) => entry.name));
      syncSelection();
    } else if (event.key === "Escape" && state.selected.size) {
      event.stopPropagation();
      state.selected.clear();
      syncSelection();
    }
  }

  function onDocumentKeydown(event) {
    if (!state.visible || document.querySelector("dialog[open], .popup-root:not(.hidden)")) {
      return;
    }
    const typing = event.target.closest?.("input, textarea, select, [contenteditable]");
    if (event.key === "F5") {
      event.preventDefault();
      open(state.remote, state.path, { keepSelection: true });
    } else if (event.key === "Backspace" && !typing) {
      event.preventDefault();
      goUp();
    }
  }

  function fillRemotes() {
    const current = state.remote;
    const options = state.remotes.map((name) => {
      const option = document.createElement("option");
      option.value = name;
      option.textContent = name;
      return option;
    });
    ui.remote.replaceChildren(...options);
    ui.remote.disabled = !state.remotes.length;
    if (current && state.remotes.includes(current)) {
      ui.remote.value = current;
    }
    void markEncrypted();
  }

  async function markEncrypted() {
    try {
      const entries = await bridge().listRemoteEntries();
      const encrypted = new Set(entries.filter((entry) => entry.type === "crypt").map((entry) => entry.name));
      for (const option of ui.remote.options) {
        option.textContent = encrypted.has(option.value) ? `${option.value} 🔒` : option.value;
      }
    } catch {}
  }

  function showNoRemotes() {
    state.remote = "";
    state.path = "";
    state.entries = [];
    renderCrumbs();
    renderFooter();
    showState({
      icon: "i-cloud",
      title: "No remotes yet",
      text: "Add a remote first, then browse it here.",
      action: { label: "Manage remotes", run: () => $("manage-remotes")?.click() },
    });
  }

  function setRemotes(list) {
    state.remotes = Array.isArray(list) ? [...list] : [];
    cache.keepRemotes(state.remotes);
    fillRemotes();
    if (!state.started) {
      return;
    }
    if (!state.remotes.length) {
      showNoRemotes();
    } else if (!state.remotes.includes(state.remote)) {
      open(state.remotes[0], "");
    }
  }

  async function start() {
    state.started = true;
    if (!state.remotes.length) {
      try {
        state.remotes = await bridge().listRemotes();
      } catch (error) {
        showState({
          icon: "i-cloud",
          title: "Couldn't list your remotes",
          text: error.message || "",
          action: { label: "Try again", run: () => start() },
        });
        return;
      }
      fillRemotes();
    }
    if (!state.remotes.length) {
      showNoRemotes();
      return;
    }
    const saved = savedLocation();
    const remote = state.remotes.includes(saved.remote) ? saved.remote : state.remotes[0];
    await open(remote, remote === saved.remote ? saved.path : "");
  }

  function setTransferIcon(kind) {
    ui.transferIcon.setAttribute("href", kind === "upload" ? "#i-upload" : "#i-download");
  }

  function transferTitle(transfer, verb) {
    if (transfer.count === 1 && transfer.firstName) {
      return `${verb} ${transfer.firstName}`;
    }
    return `${verb} ${plural(transfer.count, "item")}`;
  }

  function showTransferCard(transfer) {
    ui.transfer.classList.remove("hidden", "is-failed", "is-done", "is-cancelled");
    ui.transfer.classList.add("is-running");
    setTransferIcon(transfer.kind);
    ui.transferTitle.textContent = transferTitle(transfer, transfer.kind === "upload" ? "Uploading" : "Downloading");
    ui.transferPercent.textContent = "0%";
    ui.transferBar.style.width = "0%";
    ui.transferMeta.textContent = "Starting…";
    ui.transferCancel.classList.remove("hidden");
    ui.transferCancel.disabled = false;
    ui.transferOpen.classList.add("hidden");
    ui.transferDismiss.classList.add("hidden");
  }

  async function startTransfer(request, firstName, count) {
    if (state.transfer?.running) {
      return;
    }
    state.transfer = { running: true, kind: request.kind, count, firstName, remote: state.remote, path: state.path };
    showTransferCard(state.transfer);
    renderFooter();
    try {
      await bridge().startTransfer(request);
    } catch (error) {
      state.transfer.running = false;
      finishCard("is-failed", `${request.kind === "upload" ? "Upload" : "Download"} didn't start`, error.message || "");
      renderFooter();
    }
  }

  async function download() {
    const entries = selectedEntries();
    if (!entries.length || state.transfer?.running) {
      return;
    }
    let localDir;
    try {
      localDir = await bridge().pickFolder();
    } catch {
      return;
    }
    if (!localDir) {
      return;
    }
    await startTransfer(
      {
        kind: "download",
        remote: state.remote,
        path: state.path,
        items: entries.map((entry) => ({ name: entry.name, isDir: entry.isDir })),
        localDir,
      },
      entries[0].name,
      entries.length,
    );
  }

  async function upload(paths) {
    const localPaths = (paths || []).filter(Boolean);
    if (!localPaths.length || !state.remote || state.transfer?.running) {
      return;
    }
    const first = localPaths[0].split(/[\\/]/).filter(Boolean).pop() || localPaths[0];
    await startTransfer({ kind: "upload", remote: state.remote, path: state.path, localPaths }, first, localPaths.length);
  }

  async function pickAndUpload(kind) {
    setUploadMenu(false);
    try {
      if (kind === "folder") {
        const folder = await bridge().pickFolder();
        await upload(folder ? [folder] : []);
      } else {
        await upload(await bridge().pickFiles());
      }
    } catch {}
  }

  function onProgress(progress) {
    if (!state.transfer?.running) {
      state.transfer = {
        running: true,
        kind: progress.kind,
        count: progress.count,
        firstName: progress.count === 1 ? progress.name : "",
      };
      showTransferCard(state.transfer);
      renderFooter();
    }
    const transfer = state.transfer;
    transfer.id = progress.id;
    const fraction = progress.total > 0 ? Math.min(1, progress.bytes / progress.total) : 0;
    const overall = Math.min(1, (progress.index + fraction) / Math.max(1, progress.count));
    const percent = Math.floor(overall * 100);
    ui.transferPercent.textContent = `${percent}%`;
    ui.transferBar.style.width = `${overall * 100}%`;
    const parts = [];
    if (progress.count > 1) {
      parts.push(`${progress.index + 1} of ${progress.count}`);
    }
    const current = progress.current || progress.name;
    if (progress.count > 1 || current !== transfer.firstName) {
      parts.push(current);
    }
    if (progress.total > 0) {
      parts.push(`${formatBytes(progress.bytes)} of ${formatBytes(progress.total)}`);
    }
    if (progress.speed > 0) {
      parts.push(`${formatBytes(progress.speed)}/s`);
    }
    const eta = formatDuration(progress.eta);
    if (eta && progress.eta >= 1 && progress.speed > 0) {
      parts.push(`${eta} left`);
    }
    ui.transferMeta.textContent = parts.join(" · ");
  }

  function finishCard(className, title, meta) {
    ui.transfer.classList.remove("hidden", "is-running");
    ui.transfer.classList.add(className);
    ui.transferTitle.textContent = title;
    ui.transferMeta.textContent = meta;
    ui.transferCancel.classList.add("hidden");
    ui.transferDismiss.classList.remove("hidden");
  }

  function onFinished(result) {
    const transfer = state.transfer;
    if (!transfer) {
      return;
    }
    transfer.running = false;
    const isUpload = result.kind === "upload";
    const noun = transfer.count === 1 && transfer.firstName ? transfer.firstName : plural(result.count, "item");
    const where = isUpload ? (result.path ? `${result.remote}:${result.path}` : `${result.remote}:`) : result.localDir || "";
    if (result.status === "success") {
      ui.transferPercent.textContent = "100%";
      ui.transferBar.style.width = "100%";
      finishCard("is-done", `${isUpload ? "Uploaded" : "Downloaded"} ${noun}`, isUpload ? `To ${where}` : `Saved to ${where}`);
      ui.transferOpen.classList.toggle("hidden", isUpload || !result.localDir);
      transfer.localDir = result.localDir;
    } else if (result.status === "cancelled") {
      const done = result.completed ? ` · ${result.completed} of ${result.count} finished` : "";
      finishCard("is-cancelled", `${isUpload ? "Upload" : "Download"} cancelled`, `Stopped before it was done${done}`);
    } else {
      const done = result.completed ? `${result.completed} of ${result.count} finished. ` : "";
      finishCard("is-failed", `${isUpload ? "Upload" : "Download"} failed`, `${done}${result.message}`);
    }
    if (isUpload && result.remote) {
      cache.drop(result.remote, result.path || "", { keepFolder: true });
    }
    if (isUpload && result.remote === state.remote && result.path === state.path) {
      open(state.remote, state.path, { keepSelection: true });
    }
    renderFooter();
  }

  function setUploadMenu(open) {
    ui.uploadMenu.classList.toggle("hidden", !open);
    ui.upload.setAttribute("aria-expanded", String(open));
    if (open) {
      ui.uploadMenu.querySelector("button")?.focus();
    }
  }

  function onFileDrop(event) {
    const canDrop = state.visible && state.remote && !state.transfer?.running && !state.edit;
    if (event.type === "enter" || event.type === "over") {
      if (canDrop && event.type === "enter") {
        ui.dropTarget.textContent = location();
        ui.drop.classList.remove("hidden");
      }
    } else if (event.type === "leave") {
      ui.drop.classList.add("hidden");
    } else if (event.type === "drop") {
      ui.drop.classList.add("hidden");
      if (canDrop) {
        upload(event.paths || []);
      }
    }
  }

  function show() {
    state.visible = true;
    if (!state.started) {
      start();
    } else if (state.remote) {
      open(state.remote, state.path, { keepSelection: true });
    }
  }

  function hide() {
    state.visible = false;
    ui.drop.classList.add("hidden");
    setUploadMenu(false);
    closeContext();
  }

  ui.table.addEventListener("contextmenu", onContextMenu);
  ui.context.addEventListener("click", (event) => {
    const button = event.target.closest("[data-action]");
    if (button) {
      runAction(button.dataset.action);
    }
  });
  ui.context.addEventListener("keydown", (event) => {
    const items = [...ui.context.querySelectorAll("button:not(.hidden):not(:disabled)")];
    const index = items.indexOf(document.activeElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      items[(index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length].focus();
    } else if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      event.stopPropagation();
      closeContext();
      ui.list.focus({ preventScroll: true });
    }
  });
  document.addEventListener("pointerdown", (event) => {
    if (!ui.context.contains(event.target)) {
      closeContext();
    }
  });
  ui.scroll.addEventListener("scroll", closeContext);
  window.addEventListener("resize", closeContext);
  window.addEventListener("blur", closeContext);
  ui.dialogForm.addEventListener("submit", submitDialog);
  ui.dialogCancel.addEventListener("click", closeDialog);
  $("browse-dialog-backdrop").addEventListener("click", closeDialog);
  ui.dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      closeDialog();
    }
  });
  ui.remote.addEventListener("change", () => open(ui.remote.value, ""));
  ui.up.addEventListener("click", goUp);
  ui.refresh.addEventListener("click", () => open(state.remote, state.path, { keepSelection: true }));
  ui.crumbs.addEventListener("click", (event) => {
    const crumb = event.target.closest(".browse-crumb");
    if (crumb && !crumb.classList.contains("is-current")) {
      open(state.remote, crumb.dataset.path);
    }
  });
  ui.list.addEventListener("click", onRowClick);
  ui.scroll.addEventListener("click", (event) => {
    if (event.target === ui.scroll) {
      state.selected.clear();
      syncSelection();
    }
  });
  ui.list.addEventListener("dblclick", (event) => {
    const row = event.target.closest(".browse-row");
    if (row) {
      openEntry(Number(row.dataset.index));
    }
  });
  ui.list.addEventListener("keydown", onListKeydown);
  document.addEventListener("keydown", onDocumentKeydown);
  ui.download.addEventListener("click", download);
  ui.upload.addEventListener("click", (event) => {
    event.stopPropagation();
    setUploadMenu(ui.uploadMenu.classList.contains("hidden"));
  });
  ui.uploadMenu.addEventListener("click", (event) => {
    const item = event.target.closest("[data-upload]");
    if (item) {
      pickAndUpload(item.dataset.upload);
    }
  });
  ui.uploadMenu.addEventListener("keydown", (event) => {
    const items = [...ui.uploadMenu.querySelectorAll("button")];
    const index = items.indexOf(document.activeElement);
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      items[(index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length].focus();
    } else if (event.key === "Escape") {
      event.stopPropagation();
      setUploadMenu(false);
      ui.upload.focus();
    }
  });
  document.addEventListener("click", (event) => {
    if (!event.target.closest(".browse-upload")) {
      setUploadMenu(false);
    }
  });
  ui.transferCancel.addEventListener("click", () => {
    ui.transferCancel.disabled = true;
    ui.transferMeta.textContent = "Cancelling…";
    bridge().cancelTransfer().catch(() => {});
  });
  ui.transferOpen.addEventListener("click", () => {
    if (state.transfer?.localDir) {
      bridge().showInFolder(state.transfer.localDir).catch(() => {});
    }
  });
  ui.transferDismiss.addEventListener("click", () => {
    ui.transfer.classList.add("hidden");
  });

  window.addEventListener("pagehide", cache.flush);
  window.addEventListener("beforeunload", cache.flush);

  bridge()?.onTransferProgress(onProgress);
  bridge()?.onTransferFinished(onFinished);
  bridge()?.onFileDrop(onFileDrop);

  window.Browse = { show, hide, setRemotes };
})();
