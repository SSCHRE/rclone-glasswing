(() => {
  const { cache, fileType, formatBytes, keyOf, location, placeMenu, plural, stepFocus } = window.BrowseKit;
  const actions = window.BrowseActions;
  const STORE_KEY = "glasswing.browse";
  const DRAG_THRESHOLD = 5;
  const DRAG_EDGE = 36;
  const IS_WINDOWS = navigator.userAgent.includes("Windows");
  const ONLY_ON_BLANK = new Set(["new-folder", "upload-files", "upload-folder", "refresh"]);
  const ONLY_ON_ITEMS = new Set(["copy-path", "use-source", "use-destination"]);
  const $ = (id) => document.getElementById(id);

  const ui = {
    panes: $("browse-panes"),
    divider: $("browse-divider"),
    selection: $("browse-selection"),
    status: $("browse-status"),
    uploadButton: $("browse-upload"),
    uploadMenu: $("browse-upload-menu"),
    downloadLabel: $("browse-download-label"),
    actions: $("browse-actions"),
    across: $("browse-across"),
    context: $("browse-context"),
    pending: $("browse-pending"),
    pendingTitle: $("browse-pending-title"),
    pendingHint: $("browse-pending-hint"),
    pendingCancel: $("browse-pending-cancel"),
    pendingGo: $("browse-pending-go"),
  };

  const state = {
    visible: false,
    started: false,
    remotes: [],
    encrypted: new Set(),
    split: false,
    ratio: 0.5,
    sort: { by: "name", descending: false },
    dragging: false,
    pending: [],
    pendingBusy: false,
  };
  const panes = [];
  const fileDrop = { row: null };
  let active = null;

  function bridge() {
    return window.rcloneGui;
  }

  function visiblePanes() {
    return state.split ? panes : [panes[0]];
  }

  function otherPane(pane) {
    return state.split ? panes.find((other) => other !== pane) : null;
  }

  function otherSide(pane) {
    return pane === panes[0] ? "right" : "left";
  }

  function save() {
    if (!state.started) {
      return;
    }
    try {
      localStorage.setItem(
        STORE_KEY,
        JSON.stringify({
          panes: panes.map(({ remote, path }) => ({ remote, path })),
          active: panes.indexOf(active),
          split: state.split,
          ratio: state.ratio,
          sort: state.sort,
        }),
      );
    } catch {}
  }

  function readSaved() {
    let saved = {};
    try {
      saved = JSON.parse(localStorage.getItem(STORE_KEY) || "{}") || {};
    } catch {}
    const places = Array.isArray(saved.panes) ? saved.panes : [saved];
    const clean = (place) => ({ remote: String(place?.remote || ""), path: String(place?.path || "") });
    return {
      panes: [clean(places[0]), clean(places[1])],
      active: saved.active === 1 ? 1 : 0,
      split: saved.split === true,
      ratio: Number.isFinite(saved.ratio) ? saved.ratio : 0.5,
      sort: ["name", "size", "modified"].includes(saved.sort?.by)
        ? { by: saved.sort.by, descending: Boolean(saved.sort.descending) }
        : state.sort,
    };
  }

  function activate(pane) {
    if (active === pane) {
      return;
    }
    active = pane;
    for (const other of panes) {
      other.root.classList.toggle("is-active", other === pane);
    }
    renderFooter();
    save();
  }

  function setRatio(ratio) {
    state.ratio = Math.min(0.75, Math.max(0.25, ratio));
    ui.panes.style.setProperty("--ratio", String(state.ratio));
    ui.divider.setAttribute("aria-valuenow", String(Math.round(state.ratio * 100)));
  }

  function setSplit(split) {
    const [first, second] = panes;
    state.split = split;
    ui.panes.classList.toggle("is-split", split);
    second.root.classList.toggle("hidden", !split);
    ui.divider.classList.toggle("hidden", !split);
    ui.across.classList.toggle("hidden", !split);
    for (const pane of panes) {
      pane.ui.split.classList.toggle("is-on", split);
      pane.ui.split.setAttribute("aria-pressed", String(split));
    }
    if (!split) {
      activate(first);
    } else if (second.remote && state.remotes.includes(second.remote)) {
      void second.open(second.remote, second.path, { keepSelection: true });
    } else if (first.remote) {
      void second.open(first.remote, first.path);
    }
    renderFooter();
    save();
  }

  function targetOf(pane) {
    const selected = pane.selectedEntries();
    return selected.length === 1 ? pane.pathOf(selected[0]) : pane.path;
  }

  function actionStates(pane) {
    const selected = pane.selectedEntries();
    const ready = pane.isReady();
    const some = ready && selected.length > 0;
    const single = ready && selected.length === 1;
    const folder = single && selected[0].isDir;
    const other = otherPane(pane);
    const otherReady = Boolean(other?.isReady()) && !other.search;
    const free = !actions.isTransferring();
    const folderShown = ready && !pane.search;
    const onePath = ready && selected.length <= 1;
    return {
      open: folder,
      "open-app": single && !folder,
      preview: single && window.FilePreview.supports(selected[0]),
      download: some,
      "copy-across": some && otherReady,
      "move-across": some && otherReady,
      compare: folderShown && otherReady,
      "copy-to": some,
      "move-to": some,
      reveal: single && Boolean(pane.search),
      rename: single && !pane.search && free,
      bookmark: folder,
      measure: selected.length ? some && selected.some((entry) => entry.isDir) : folderShown,
      space: folder || (folderShown && !selected.length),
      "copy-path": onePath,
      "use-source": onePath,
      "use-destination": onePath,
      delete: some && free,
      "new-folder": folderShown,
      "upload-files": folderShown,
      "upload-folder": folderShown,
      refresh: ready,
    };
  }

  function renderSelection() {
    const selected = active.selectedEntries();
    if (!selected.length) {
      ui.selection.textContent = active.remote && !active.error ? "Nothing selected" : "";
      return;
    }
    const files = selected.filter((entry) => !entry.isDir);
    const folders = selected.filter((entry) => entry.isDir);
    const measured = folders.map((entry) => window.FolderSizes.get(active.remote, active.pathOf(entry))).filter(Boolean);
    const sizes = [...files.map((entry) => entry.size || 0), ...measured.map((size) => size.bytes)];
    const parts = [];
    if (files.length) {
      parts.push(plural(files.length, "file"));
    }
    if (folders.length) {
      parts.push(plural(folders.length, "folder"));
    }
    if (sizes.length) {
      const total = sizes.reduce((sum, size) => sum + size, 0);
      parts.push(`${formatBytes(total)}${measured.length < folders.length ? "+" : ""}`);
    }
    const strong = document.createElement("strong");
    strong.textContent = `${selected.length} selected`;
    ui.selection.replaceChildren(strong, document.createTextNode(` · ${parts.join(" · ")}`));
  }

  function renderPending(canUpload) {
    const names = state.pending.map((path) => path.split(/[\\/]/).filter(Boolean).pop() || path);
    ui.pending.classList.toggle("hidden", !names.length);
    if (!names.length) {
      return;
    }
    const more = names.length > 3 ? ` and ${names.length - 3} more` : "";
    ui.pendingTitle.textContent = `${plural(names.length, "item")} from Explorer: ${names.slice(0, 3).join(", ")}${more}`;
    ui.pendingTitle.title = state.pending.slice(0, 30).join("\n");
    ui.pendingHint.textContent = canUpload
      ? `Goes to ${active.path ? location(active.remote, active.path) : active.remote}. Open another folder first if you like.`
      : "Open the folder it should go to, then click Upload here.";
    ui.pendingGo.disabled = !canUpload || state.pendingBusy;
    ui.pendingCancel.disabled = state.pendingBusy;
  }

  function queueUpload(paths) {
    state.pending = [...new Set([...state.pending, ...paths])];
    renderFooter();
  }

  async function uploadPending() {
    const paths = [...state.pending];
    state.pendingBusy = true;
    renderFooter();
    try {
      if (await actions.upload(paths, { remote: active.remote, path: active.path })) {
        state.pending = state.pending.filter((path) => !paths.includes(path));
      }
    } finally {
      state.pendingBusy = false;
      renderFooter();
    }
  }

  function renderFooter() {
    if (!active) {
      return;
    }
    let status = "";
    if (active.remote && !active.error && !active.search) {
      status = active.loading ? "Loading…" : `${plural(active.entries.length, "item")}${active.updating ? " · updating…" : ""}`;
    }
    ui.status.textContent = status;
    ui.status.classList.toggle("is-visible", Boolean(status));
    renderSelection();
    const states = actionStates(active);
    for (const button of ui.actions.querySelectorAll("[data-action]")) {
      button.disabled = !states[button.dataset.action];
    }
    ui.uploadButton.disabled = !states["upload-files"];
    renderPending(states["upload-files"]);
    ui.downloadLabel.textContent = active.selected.size > 1 ? `Download ${active.selected.size}` : "Download";
    const side = otherSide(active);
    for (const [action, label] of [["copy-across", "Copy"], ["move-across", "Move"]]) {
      const button = ui.actions.querySelector(`[data-action="${action}"]`);
      button.textContent = side === "right" ? `${label} →` : `← ${label}`;
      button.title = `${label} to the ${side} side`;
    }
  }

  function closeContext() {
    ui.context.classList.add("hidden");
  }

  function closeMenus() {
    closeContext();
    window.Bookmarks.close();
  }

  function isOffered(action, states, pane, selected) {
    if (ONLY_ON_BLANK.has(action)) {
      return states[action] && !selected.length;
    }
    if (ONLY_ON_ITEMS.has(action)) {
      return states[action] && selected.length > 0;
    }
    if (action === "compare") {
      return states.compare && states.open;
    }
    if (action === "delete") {
      return selected.length > 0;
    }
    if (action === "rename") {
      return selected.length === 1 && !pane.search;
    }
    return states[action];
  }

  function openMenu(pane, left, top) {
    setUploadMenu(false);
    activate(pane);
    const selected = pane.selectedEntries();
    const states = actionStates(pane);
    const side = otherSide(pane);
    const what = selected.length > 1 ? ` ${selected.length} items` : "";
    const marked = states.bookmark && window.Bookmarks.has(pane.remote, pane.pathOf(selected[0]));
    const labels = {
      "copy-across": `Copy${what} to the ${side}`,
      "move-across": `Move${what} to the ${side}`,
      compare: `Compare with the ${side}`,
      bookmark: marked ? "Remove bookmark" : "Add bookmark",
      download: `Download${what}`,
      delete: `Delete${what}`,
    };
    let group = false;
    let divider = null;
    for (const child of ui.context.children) {
      const { action } = child.dataset;
      if (!action) {
        child.classList.add("hidden");
        divider = group ? child : divider;
        group = false;
        continue;
      }
      const offered = isOffered(action, states, pane, selected);
      child.classList.toggle("hidden", !offered);
      child.disabled = !states[action];
      if (labels[action]) {
        child.querySelector("span").textContent = labels[action];
      }
      if (offered) {
        divider?.classList.remove("hidden");
        divider = null;
        group = true;
      }
    }
    ui.context.classList.remove("hidden");
    ui.context.scrollTop = 0;
    placeMenu(ui.context, left, top);
    ui.context.querySelector("button:not(.hidden):not(:disabled)")?.focus({ preventScroll: true });
  }

  function runAction(action) {
    const pane = active;
    const [entry] = pane.selectedEntries();
    const { remote } = pane;
    const here = { remote, path: pane.path };
    closeMenus();
    setUploadMenu(false);
    pane.focusList();
    const run = {
      open: () => pane.openEntry(entry),
      "open-app": () => openWithApp(pane, entry),
      preview: () => previewEntry(pane, entry),
      download: () => actions.download(pane.selection()),
      "copy-across": () => placeAcross(pane, "copy"),
      "move-across": () => placeAcross(pane, "move"),
      compare: compareSides,
      "copy-to": () => actions.pickAndPlace(pane.selection(), "copy"),
      "move-to": () => actions.pickAndPlace(pane.selection(), "move"),
      reveal: () => pane.reveal(remote, pane.pathOf(entry)),
      rename: () => askRename(pane),
      bookmark: () => window.Bookmarks.toggle(remote, pane.pathOf(entry)),
      measure: () => measure(pane),
      space: () => window.SpaceView.open(remote, targetOf(pane), openRemote),
      "copy-path": () => copyPath(location(remote, targetOf(pane))),
      "use-source": () => window.usePathInJob("source", location(remote, targetOf(pane))),
      "use-destination": () => window.usePathInJob("destination", location(remote, targetOf(pane))),
      delete: () => actions.askDelete(pane.selection()),
      "new-folder": () => actions.askNewFolder(here),
      "upload-files": () => actions.pickAndUpload(here, "files"),
      "upload-folder": () => actions.pickAndUpload(here, "folder"),
      refresh: () => pane.refresh(),
    };
    void run[action]();
  }

  async function copyPath(path) {
    try {
      await navigator.clipboard.writeText(path);
      window.Toast.show({ key: "copy-path", title: "Path copied", text: path, duration: 2500 });
    } catch {
      window.Toast.show({ title: "Couldn't copy the path", text: path, tone: "error" });
    }
  }

  function askRename(pane) {
    const [entry, ...others] = pane.selectedEntries();
    if (entry && !others.length && !pane.search) {
      actions.askRename({ remote: pane.remote, path: pane.path }, entry);
    }
  }

  function measure(pane) {
    const folders = pane.selectedEntries().filter((entry) => entry.isDir);
    const paths = folders.length ? folders.map((entry) => pane.pathOf(entry)) : [pane.path];
    if (!folders.length) {
      window.Toast.show({
        key: `size-${pane.location()}`,
        title: "Measuring this folder",
        text: "Big folders can take a while. You can keep browsing.",
        tone: "running",
      });
    }
    window.FolderSizes.measure(pane.remote, paths, { announce: !folders.length });
  }

  function previewEntry(pane, entry) {
    window.FilePreview.open(entry, {
      remote: pane.remote,
      path: pane.path,
      files: () => pane.rows,
      fileType,
      formatBytes,
      onSelect: (key) => pane.selectName(key),
      onClose: () => pane.focusList(),
    });
  }

  function openWithApp(pane, entry) {
    const { name, size, modTime } = entry;
    void actions.openWithApp({ remote: pane.remote, path: pane.pathOf(entry), name, size: size ?? null, modTime: modTime || "" });
  }

  function placeAcross(pane, kind) {
    const { remote, path } = otherPane(pane);
    return actions.place(pane.selection(), { remote, path }, kind);
  }

  function compareSides() {
    const [left, right] = panes.map((pane) => {
      const selected = pane.selectedEntries();
      const folder = selected.length === 1 && selected[0].isDir;
      return { pane, remote: pane.remote, path: folder ? pane.pathOf(selected[0]) : pane.path };
    });
    if (left.remote === right.remote && left.path === right.path) {
      window.Toast.show({ title: "Both sides show the same folder", text: "Open another folder on one side first.", tone: "info" });
      return;
    }
    compare({ left, right });
  }

  function compare(request) {
    window.FolderCompare.open({
      ...request,
      isEncrypted: (remote) => state.encrypted.has(remote),
      onShow: (pane, remote, path) => {
        const target = state.split ? pane : panes[0];
        activate(target);
        void target.reveal(remote, path);
      },
      onCopy: (copy) => {
        const { left, right, method, oneWay } = copy.task;
        void actions.copyCompared({ ...copy, again: () => compare({ left, right, method, oneWay, autoStart: true }) });
      },
    });
  }

  function dropTarget(source, from, { clientX, clientY, ctrlKey, altKey, shiftKey }) {
    const element = document.elementFromPoint(clientX, clientY);
    const pane = visiblePanes().find((candidate) => candidate.ui.table.contains(element));
    if (!pane?.isReady()) {
      return null;
    }
    const folder = pane.folderRowAt(element);
    const same = pane === source;
    if (!folder && (same || pane.search)) {
      return null;
    }
    const copying = same ? ctrlKey || altKey : !shiftKey;
    const destination = { remote: pane.remote, path: folder ? pane.pathOf(folder.entry) : pane.path };
    if (actions.whyNot(from, destination)) {
      return null;
    }
    return {
      pane,
      destination,
      row: folder?.row || null,
      kind: copying ? "copy" : "move",
      name: folder?.entry.name || pane.location(),
    };
  }

  function startDrag(pane, event, index) {
    const origin = { x: event.clientX, y: event.clientY };
    let last = event;
    let from = null;
    let ghost = null;
    let target = null;
    let frame = 0;

    const mark = (next) => {
      target?.row?.classList.remove("is-drop-folder");
      target?.pane.root.classList.remove("is-drop-pane");
      target = next;
      (target?.row || target?.pane.root)?.classList.add(target.row ? "is-drop-folder" : "is-drop-pane");
      const what = from.items.length === 1 ? from.entries[0].name : `${from.items.length} items`;
      ghost.textContent = target ? `${target.kind === "move" ? "Move" : "Copy"} ${what} to ${target.name}` : what;
      ghost.classList.toggle("is-allowed", Boolean(target));
    };
    const update = ({ ctrlKey, altKey, shiftKey }) => {
      if (from) {
        const { clientX, clientY } = last;
        mark(dropTarget(pane, from, { clientX, clientY, ctrlKey, altKey, shiftKey }));
      }
    };
    const scroll = () => {
      frame = requestAnimationFrame(scroll);
      for (const { ui: parts } of visiblePanes()) {
        const box = parts.scroll.getBoundingClientRect();
        if (last.clientX < box.left || last.clientX > box.right || last.clientY < box.top || last.clientY > box.bottom) {
          continue;
        }
        const above = box.top + DRAG_EDGE - last.clientY;
        const below = last.clientY - (box.bottom - DRAG_EDGE);
        if (above > 0 || below > 0) {
          parts.scroll.scrollTop += above > 0 ? -above / 3 : below / 3;
          update(last);
        }
      }
    };
    const lift = () => {
      if (!pane.selected.has(keyOf(pane.rows[index]))) {
        pane.selectOnly(index);
      }
      from = pane.selection();
      ghost = document.createElement("div");
      ghost.className = "browse-ghost";
      document.body.append(ghost);
      document.body.classList.add("is-dragging-rows");
      state.dragging = true;
      frame = requestAnimationFrame(scroll);
    };
    const finish = (dropped, buttonDown = false) => {
      window.removeEventListener("pointermove", onMove, true);
      window.removeEventListener("pointerup", onUp, true);
      window.removeEventListener("pointercancel", onCancel, true);
      window.removeEventListener("blur", onCancel);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("keyup", onKey, true);
      if (!from) {
        return;
      }
      const result = target;
      mark(null);
      ghost.remove();
      document.body.classList.remove("is-dragging-rows");
      cancelAnimationFrame(frame);
      state.dragging = false;
      window.BrowsePane.swallowClick(buttonDown);
      if (dropped && result) {
        activate(result.pane);
        void actions.place(from, result.destination, result.kind);
      }
    };
    const onMove = (move) => {
      last = move;
      if (!from && Math.hypot(move.clientX - origin.x, move.clientY - origin.y) < DRAG_THRESHOLD) {
        return;
      }
      if (!from) {
        lift();
      }
      move.preventDefault();
      ghost.style.transform = `translate(${move.clientX + 14}px, ${move.clientY + 14}px)`;
      update(move);
    };
    const onUp = (up) => {
      last = up;
      update(up);
      finish(true);
    };
    const onCancel = () => finish(false);
    const onKey = (key) => {
      if (key.key === "Escape" && from) {
        key.preventDefault();
        key.stopPropagation();
        finish(false, true);
      } else {
        update(key);
      }
    };
    window.addEventListener("pointermove", onMove, true);
    window.addEventListener("pointerup", onUp, true);
    window.addEventListener("pointercancel", onCancel, true);
    window.addEventListener("blur", onCancel);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("keyup", onKey, true);
  }

  function markFileDrop(target) {
    const row = target?.folder?.row || null;
    if (fileDrop.row !== row) {
      fileDrop.row?.classList.remove("is-drop-folder");
      row?.classList.add("is-drop-folder");
      fileDrop.row = row;
    }
    for (const pane of panes) {
      pane.showDrop(target?.pane === pane && !row ? pane.location() : "");
    }
  }

  function fileDropTarget(position) {
    if (!state.visible || !position || document.querySelector(".popup-root:not(.hidden)")) {
      return null;
    }
    const scale = IS_WINDOWS ? window.devicePixelRatio : 1;
    const element = document.elementFromPoint(position.x / scale, position.y / scale);
    const under = visiblePanes().find((pane) => pane.root.contains(element));
    const pane = under || (state.split ? null : panes[0]);
    if (!pane?.isReady() || pane.search) {
      return null;
    }
    return { pane, folder: IS_WINDOWS ? pane.folderRowAt(element) : null };
  }

  function onFileDrop(event) {
    const target = event.type === "leave" ? null : fileDropTarget(event.position);
    markFileDrop(event.type === "drop" ? null : target);
    if (event.type === "drop" && target) {
      const { pane, folder } = target;
      activate(pane);
      void actions.upload(event.paths, { remote: pane.remote, path: folder ? pane.pathOf(folder.entry) : pane.path });
    }
  }

  function setUploadMenu(open) {
    ui.uploadMenu.classList.toggle("hidden", !open);
    ui.uploadButton.setAttribute("aria-expanded", String(open));
    if (open) {
      ui.uploadMenu.querySelector("button")?.focus();
    }
  }

  function shortcutFor(event) {
    const typing = event.target.closest?.("input, textarea, select, [contenteditable]");
    const control = event.ctrlKey || event.metaKey;
    const key = event.key.toLowerCase();
    if (key === "f5") {
      return () => active.refresh();
    }
    if (control && event.code === "Backslash") {
      return () => setSplit(!state.split);
    }
    if (control && key === "tab" && state.split) {
      return () => otherPane(active).focusList();
    }
    if (control && key === "d" && !event.shiftKey && !event.altKey) {
      return () => active.toggleBookmark();
    }
    if (control && key === "f") {
      return () => active.ui.search.select();
    }
    if (typing || control) {
      return null;
    }
    if (key === "backspace") {
      return () => active.goUp();
    }
    if (event.altKey && (key === "arrowleft" || key === "arrowright")) {
      return () => active.goHistory(key === "arrowleft" ? -1 : 1);
    }
    return null;
  }

  function bindDivider() {
    let dragging = false;
    ui.divider.addEventListener("pointerdown", (event) => {
      dragging = true;
      ui.divider.setPointerCapture(event.pointerId);
      event.preventDefault();
    });
    ui.divider.addEventListener("pointermove", (event) => {
      if (dragging) {
        const box = ui.panes.getBoundingClientRect();
        setRatio((event.clientX - box.left) / box.width);
      }
    });
    for (const type of ["pointerup", "pointercancel"]) {
      ui.divider.addEventListener(type, () => {
        dragging = false;
        save();
      });
    }
    ui.divider.addEventListener("dblclick", () => {
      setRatio(0.5);
      save();
    });
    ui.divider.addEventListener("keydown", (event) => {
      if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
        event.preventDefault();
        setRatio(state.ratio + (event.key === "ArrowLeft" ? -0.02 : 0.02));
        save();
      }
    });
  }

  async function fillRemotes() {
    const fill = () => panes.forEach((pane) => pane.fillRemotes(state.remotes, state.encrypted));
    fill();
    try {
      const entries = await bridge().listRemoteEntries();
      state.encrypted = new Set(entries.filter((entry) => entry.type === "crypt").map((entry) => entry.name));
      fill();
    } catch {}
  }

  function showNoRemotes() {
    for (const pane of panes) {
      pane.clear();
      pane.showState({
        icon: "i-cloud",
        title: "No remotes yet",
        text: "Add a remote first, then browse it here.",
        action: { label: "Manage remotes", run: () => $("manage-remotes")?.click() },
      });
    }
    renderFooter();
  }

  function setRemotes(list) {
    state.remotes = Array.isArray(list) ? [...list] : [];
    cache.keepRemotes(state.remotes);
    void fillRemotes();
    if (!state.started) {
      return;
    }
    if (!state.remotes.length) {
      showNoRemotes();
      return;
    }
    for (const pane of visiblePanes()) {
      if (!state.remotes.includes(pane.remote)) {
        void pane.open(state.remotes[0], "");
      }
    }
  }

  async function start() {
    if (!state.remotes.length) {
      try {
        state.remotes = await bridge().listRemotes();
      } catch (error) {
        panes[0].showState({
          icon: "i-cloud",
          title: "Couldn't list your remotes",
          text: error.message || "",
          action: { label: "Try again", run: () => start() },
          error: true,
        });
        return;
      }
      void fillRemotes();
    }
    const saved = readSaved();
    state.started = true;
    if (!state.remotes.length) {
      showNoRemotes();
      return;
    }
    const [first, second] = saved.panes;
    const known = state.remotes.includes(first.remote);
    Object.assign(panes[1], second);
    void panes[0].open(known ? first.remote : state.remotes[0], known ? first.path : "");
    if (saved.split) {
      setSplit(true);
      activate(panes[saved.active]);
    }
  }

  function show() {
    state.visible = true;
    if (!state.started) {
      void start();
      return;
    }
    for (const pane of visiblePanes()) {
      if (pane.remote && !pane.search) {
        void pane.open(pane.remote, pane.path, { keepSelection: true });
      }
    }
  }

  function hide() {
    state.visible = false;
    markFileDrop(null);
    setUploadMenu(false);
    closeMenus();
  }

  function openRemote(name, path = "") {
    if (!state.remotes.includes(name)) {
      state.remotes.push(name);
      void fillRemotes();
    }
    state.started = true;
    void active.open(name, path);
  }

  const host = {
    activate,
    changed: (pane) => {
      if (pane === active || state.split) {
        renderFooter();
      }
    },
    closeMenus,
    isSplit: () => state.split,
    moved: save,
    openFile: (pane, entry) => (window.FilePreview.supports(entry) ? previewEntry(pane, entry) : openWithApp(pane, entry)),
    openMenu,
    remotes: () => state.remotes,
    remove: (pane) => actions.askDelete(pane.selection()),
    rename: askRename,
    sortBy: (by) => {
      state.sort = { by, descending: state.sort.by === by && !state.sort.descending };
      panes.forEach((pane) => pane.setSort(state.sort));
      save();
    },
    startDrag,
    toggleSplit: () => setSplit(!state.split),
  };

  actions.init({
    focus: () => active.focusList(),
    refreshFolder: (remote, path, select = "") => {
      if (!state.visible) {
        return;
      }
      for (const pane of visiblePanes()) {
        if (pane.shows(remote, path)) {
          void pane.open(remote, path, { keepSelection: true, select: pane === active ? select : "" });
        }
      }
    },
    removeMatches: (remote, paths) => panes.forEach((pane) => pane.removeMatches(remote, paths)),
    shownEntries: (remote, path) =>
      visiblePanes().find((pane) => pane.shows(remote, path) && pane.isReady() && !pane.updating)?.entries || null,
    transfersChanged: renderFooter,
  });

  panes.push(new window.BrowsePane(host), new window.BrowsePane(host));
  ui.panes.prepend(panes[0].root);
  ui.panes.append(panes[1].root);
  panes[1].root.classList.add("hidden");
  const { sort, ratio } = readSaved();
  state.sort = sort;
  panes.forEach((pane) => pane.setSort(sort));
  setRatio(ratio);
  activate(panes[0]);
  bindDivider();

  for (const menu of [ui.context, ui.actions]) {
    menu.addEventListener("click", (event) => {
      const button = event.target.closest("[data-action]");
      if (button) {
        runAction(button.dataset.action);
      }
    });
  }
  ui.context.addEventListener("keydown", (event) => {
    if (stepFocus(event, [...ui.context.querySelectorAll("button:not(.hidden):not(:disabled)")])) {
      return;
    }
    if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      event.stopPropagation();
      closeContext();
      active.focusList();
    }
  });
  ui.context.addEventListener("contextmenu", (event) => event.preventDefault());
  document.addEventListener("pointerdown", (event) => {
    if (!ui.context.contains(event.target)) {
      closeContext();
    }
  });
  window.addEventListener("resize", closeContext);
  window.addEventListener("blur", closeContext);

  ui.uploadButton.addEventListener("click", () => setUploadMenu(ui.uploadMenu.classList.contains("hidden")));
  ui.uploadMenu.addEventListener("keydown", (event) => {
    if (!stepFocus(event, [...ui.uploadMenu.querySelectorAll("button")]) && event.key === "Escape") {
      event.stopPropagation();
      setUploadMenu(false);
      ui.uploadButton.focus();
    }
  });
  document.addEventListener("click", (event) => {
    if (!event.target.closest(".browse-upload")) {
      setUploadMenu(false);
    }
  });

  const isFree = () => state.visible && !state.dragging && !document.querySelector("dialog[open], .popup-root:not(.hidden)");
  document.addEventListener("keydown", (event) => {
    const run = isFree() ? shortcutFor(event) : null;
    if (run) {
      event.preventDefault();
      run();
    }
  });
  document.addEventListener("mouseup", (event) => {
    if ((event.button === 3 || event.button === 4) && isFree()) {
      event.preventDefault();
      active.goHistory(event.button === 3 ? -1 : 1);
    }
  });

  ui.pendingGo.addEventListener("click", () => void uploadPending());
  ui.pendingCancel.addEventListener("click", () => {
    state.pending = [];
    renderFooter();
  });

  bridge()?.onFileDrop(onFileDrop);

  window.Browse = { show, hide, setRemotes, openRemote, queueUpload };
})();
