(() => {
  const { baseOf, cache, formatBytes, isInside, joinPath, listFolder, location, parentOf, usage } = window.BrowseKit;
  const LARGE_FILE = 500 * 1000 * 1000;
  const $ = (id) => document.getElementById(id);

  const ui = {
    dialog: $("browse-dialog"),
    form: $("browse-dialog-form"),
    title: $("browse-dialog-title"),
    text: $("browse-dialog-text"),
    input: $("browse-dialog-input"),
    error: $("browse-dialog-error"),
    cancel: $("browse-dialog-cancel"),
    go: $("browse-dialog-go"),
  };

  const transfers = {};
  let host = null;
  let edit = null;

  function bridge() {
    return window.rcloneGui;
  }

  function toast(options) {
    window.Toast.show(options);
  }

  function begin(kind, batch) {
    transfers[kind].enqueue(batch);
    host.transfersChanged();
  }

  function isTransferring() {
    return Object.values(transfers).some((panel) => panel.running);
  }

  function isBusyFor(kind) {
    const busy = Object.entries(transfers).some(
      ([other, panel]) => panel.running && other !== kind && (kind === "move" || other === "move"),
    );
    if (busy) {
      toast({ key: "busy", title: "Another transfer is still running", text: "Try again once it's done.", tone: "info" });
    }
    return busy;
  }

  function renderDialog() {
    const { busy, error, go, going } = edit;
    ui.go.textContent = busy ? going : go;
    ui.go.disabled = busy;
    ui.cancel.disabled = busy;
    ui.input.disabled = busy;
    ui.error.textContent = error;
    ui.error.classList.toggle("hidden", !error);
  }

  function showDialog(next) {
    edit = { busy: false, error: "", ...next };
    const { input, danger } = edit;
    ui.input.classList.toggle("hidden", input === undefined);
    ui.form.classList.toggle("error", Boolean(danger));
    ui.go.classList.toggle("btn-run", !danger);
    ui.go.classList.toggle("btn-danger-solid", Boolean(danger));
    ui.title.textContent = edit.title;
    ui.text.textContent = edit.text || "";
    renderDialog();
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    if (input === undefined) {
      (danger ? ui.cancel : ui.go).focus();
      return;
    }
    ui.input.value = input;
    ui.input.setAttribute("aria-label", edit.label);
    ui.input.focus();
    ui.input.setSelectionRange(0, edit.selectTo ?? input.length);
  }

  function hideDialog() {
    edit = null;
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
    host.focus();
  }

  function cancelDialog() {
    if (!edit || edit.busy) {
      return;
    }
    const { onCancel } = edit;
    hideDialog();
    onCancel?.();
  }

  function confirm({ title, text, go, danger = false }) {
    if (edit) {
      return Promise.resolve(false);
    }
    return new Promise((resolve) => {
      showDialog({ title, text, go, danger, onCancel: () => resolve(false), submit: () => resolve(true) });
    });
  }

  async function submitDialog(event) {
    event.preventDefault();
    const current = edit;
    if (!current || current.busy) {
      return;
    }
    if (!current.going) {
      hideDialog();
      current.submit();
      return;
    }
    current.busy = true;
    current.error = "";
    renderDialog();
    try {
      await current.submit();
      hideDialog();
    } catch (error) {
      current.busy = false;
      current.error = error.message;
      renderDialog();
      (current.input === undefined ? ui.cancel : ui.input).focus();
    }
  }

  function typedName() {
    const name = ui.input.value.trim();
    if (!name || name === "." || name === ".." || /[\\/]/.test(name)) {
      throw new Error("A name can't be empty or contain / or \\.");
    }
    return name;
  }

  function listNames(names) {
    const shown = names.slice(0, 3).map((name) => `"${name}"`);
    const more = names.length - shown.length;
    return `${shown.join(", ")}${more > 0 ? ` and ${more} more` : ""}`;
  }

  async function existingNames({ remote, path }) {
    const entries = host.shownEntries(remote, path) || (await listFolder(remote, path));
    return new Set(entries.map((entry) => entry.name.toLowerCase()));
  }

  async function confirmPlacing(names, destination, { verb, always = false }) {
    let taken;
    try {
      const existing = await existingNames(destination);
      taken = names.filter((name) => existing.has(name.toLowerCase()));
    } catch (error) {
      toast({ title: "Couldn't check that folder", text: error.message, tone: "error" });
      return false;
    }
    const where = location(destination.remote, destination.path);
    const warning = taken.length
      ? `${listNames(taken)} ${taken.length === 1 ? "is" : "are"} already in ${where}. Files with the same name get replaced.`
      : "";
    if (!warning && !always) {
      return true;
    }
    const what = names.length === 1 ? `"${names[0]}"` : `${names.length} items`;
    return confirm({
      title: warning && !always ? "Replace what's already there?" : `${verb} ${what}?`,
      text: warning || `To ${where}.`,
      go: warning && !always ? "Replace" : verb,
      danger: Boolean(warning),
    });
  }

  function whyNot(from, destination) {
    if (from.remote !== destination.remote) {
      return "";
    }
    const paths = from.items.map((item) => ({ ...item, path: joinPath(from.path, item.name) }));
    if (paths.some((item) => item.isDir && isInside(destination.path, item.path))) {
      return "A folder can't go inside itself.";
    }
    if (paths.some((item) => parentOf(item.path) === destination.path)) {
      return paths.length === 1 ? "It's already in that folder." : "Some of these are already in that folder.";
    }
    return "";
  }

  function panelItems(entries) {
    return entries.map(({ name, isDir, size }) => ({ name, isDir, size: isDir ? null : size ?? null }));
  }

  async function place(from, destination, kind, { ask = kind === "move" } = {}) {
    if (!from.items.length || isBusyFor(kind)) {
      return;
    }
    const verb = kind === "move" ? "Move" : "Copy";
    const problem = whyNot(from, destination);
    if (problem) {
      toast({ title: `Can't ${verb.toLowerCase()} there`, text: problem, tone: "info" });
      return;
    }
    const names = from.entries.map((entry) => entry.name);
    if (!(await confirmPlacing(names, destination, { verb, always: ask })) || isBusyFor(kind)) {
      return;
    }
    begin(kind, {
      items: panelItems(from.entries),
      request: { kind, remote: from.remote, path: from.path, items: from.items, destination },
      from,
      changes: [{ ...destination, names }],
    });
  }

  function pickAndPlace(from, kind) {
    window.FolderPicker.show({
      from,
      verb: kind === "move" ? "Move" : "Copy",
      onPick: (destination) => void place(from, destination, kind, { ask: false }),
    });
  }

  async function copyCompared({ files, label, source, destination, overwrite, done, again }) {
    if (isBusyFor("copy")) {
      return;
    }
    const from = location(source.remote, source.path);
    const to = location(destination.remote, destination.path);
    const confirmed = await confirm({
      title: `Copy ${label}?`,
      text: overwrite ? `The versions in ${to} are replaced with the ones from ${from}.` : `From ${from} to ${to}.`,
      go: "Copy",
      danger: overwrite,
    });
    if (!confirmed || isBusyFor("copy")) {
      return;
    }
    done();
    const place = { remote: destination.remote, path: destination.path };
    begin("copy", {
      items: [{ name: label, isDir: true, size: null }],
      request: { kind: "copy", remote: source.remote, path: source.path, files, overwrite, destination: place },
      changes: [place],
      done: () =>
        toast({
          title: `Copied ${label}`,
          text: `To ${to}`,
          duration: 12000,
          action: { label: "Compare again", run: again },
        }),
    });
  }

  async function download(from) {
    if (!from.items.length || isBusyFor("download")) {
      return;
    }
    const localDir = await bridge()
      .pickFolder()
      .catch(() => null);
    if (!localDir || isBusyFor("download")) {
      return;
    }
    begin("download", {
      items: panelItems(from.entries),
      request: { kind: "download", remote: from.remote, path: from.path, items: from.items, localDir },
    });
  }

  async function upload(paths, destination) {
    const localPaths = (paths || []).filter(Boolean);
    if (!localPaths.length || isBusyFor("upload")) {
      return false;
    }
    const items = await bridge().localItems(localPaths);
    const names = items.map((item) => item.name);
    if (!(await confirmPlacing(names, destination, { verb: "Upload" })) || isBusyFor("upload")) {
      return false;
    }
    begin("upload", {
      items,
      request: { kind: "upload", remote: destination.remote, path: destination.path, localPaths },
      changes: [{ ...destination, names }],
    });
    return true;
  }

  async function pickAndUpload(destination, kind) {
    const picked = await (kind === "folder" ? bridge().pickFolder() : bridge().pickFiles()).catch(() => null);
    await upload([picked].flat(), destination);
  }

  async function openWithApp(request) {
    const { name, size } = request;
    const slow = size > LARGE_FILE ? ` It's ${formatBytes(size)}, so that can take a while.` : "";
    const confirmed = await confirm({
      title: `Open "${name}"?`,
      text: `This downloads a copy and opens it with the default app on your computer.${slow}`,
      go: "Open",
    });
    if (confirmed) {
      await openCopy(request);
    }
  }

  async function openCopy(request, downloaded = false) {
    const { remote, path, name, size, modTime } = request;
    try {
      const result = await bridge().openCopy(remote, path, size, modTime);
      if (result.status === "blocked") {
        toast({
          title: `${name} wasn't opened`,
          text: "Programs from your remotes are never started from here. The copy is downloaded, so you can start it yourself.",
          tone: "info",
          duration: 15000,
          action: { label: "Show in folder", run: () => bridge().showInFolder(result.localDir).catch(() => {}) },
        });
      } else if (result.status === "opened") {
        toast({ title: `Opened ${name}`, text: "This is a copy, changes aren't saved back by themselves." });
      } else if (downloaded) {
        throw new Error("The downloaded copy isn't there anymore.");
      } else if (transfers.open.running) {
        toast({ title: "Another file is still being opened", text: "Wait until that one is done.", tone: "info" });
      } else if (!isBusyFor("open")) {
        begin("open", {
          items: [{ name, isDir: false, size }],
          request: { kind: "open", remote, path: parentOf(path), items: [{ name, isDir: false }], size, modTime },
          done: () => openCopy(request, true),
        });
      }
    } catch (error) {
      toast({ title: `Couldn't open ${name}`, text: error.message, tone: "error" });
    }
  }

  function onCopyChanged({ remote, path, name, localPath, canUpload }) {
    const localDir = localPath.replace(/[\\/][^\\/]*$/, "");
    toast({
      key: `changed-${localPath}`,
      title: `${name} was changed`,
      text: `Your changes are only on this computer${canUpload ? `. Upload to put them on ${remote}.` : "."}`,
      tone: "info",
      duration: 30000,
      action: canUpload
        ? { label: "Upload", run: () => void upload([localPath], { remote, path: parentOf(path) }) }
        : { label: "Show in folder", run: () => bridge().showInFolder(localDir).catch(() => {}) },
    });
  }

  function folderChanged(remote, path, names = null) {
    for (const changed of names ? names.map((name) => joinPath(path, name)) : [path]) {
      cache.drop(remote, changed, { keepFolder: !names });
      window.FolderSizes.drop(remote, changed);
    }
    host.refreshFolder(remote, path);
  }

  function foldersChanged(remote, paths) {
    for (const folder of new Set(paths.map(parentOf))) {
      folderChanged(
        remote,
        folder,
        paths.filter((path) => parentOf(path) === folder).map(baseOf),
      );
    }
  }

  function itemsGone(remote, paths) {
    for (const folder of new Set(paths.map(parentOf))) {
      const gone = new Set(paths.filter((path) => parentOf(path) === folder));
      const known = cache.get(remote, folder);
      if (known) {
        cache.set(remote, folder, known.filter((entry) => !gone.has(joinPath(folder, entry.name))));
      }
    }
    foldersChanged(remote, paths);
    host.removeMatches(remote, paths);
  }

  function onBatchFinished(result, batch) {
    for (const { remote, path, names } of batch.changes || []) {
      folderChanged(remote, path, names);
      void usage.load(remote, { force: true });
    }
    if (batch.from && batch.request.kind === "move") {
      const { remote, path, items } = batch.from;
      const paths = items.map((item) => joinPath(path, item.name));
      if (result.status === "success") {
        itemsGone(remote, paths);
      } else {
        foldersChanged(remote, paths);
      }
      void usage.load(remote, { force: true });
    }
    if (result.status === "success") {
      batch.done?.();
    }
  }

  function askDelete(from) {
    if (!from.items.length || isTransferring()) {
      return;
    }
    let { items } = from;
    const one = items.length === 1;
    const contents = items.some((item) => item.isDir) ? `Everything inside ${one ? "it" : "the folders"} goes too. ` : "";
    showDialog({
      title: one ? `Delete "${from.entries[0].name}"?` : `Delete ${items.length} items?`,
      text: `${contents}Most remotes don't have a recycle bin, so this usually can't be undone.`,
      go: "Delete",
      going: "Deleting…",
      danger: true,
      submit: async () => {
        const result = await bridge().deleteEntries(from.remote, from.path, items);
        const gone = new Set(result.deleted);
        items = items.filter((item) => !gone.has(item.name));
        itemsGone(
          from.remote,
          result.deleted.map((name) => joinPath(from.path, name)),
        );
        void usage.load(from.remote, { force: true });
        if (result.error) {
          throw new Error(result.error);
        }
      },
    });
  }

  function askRename({ remote, path }, entry) {
    if (isTransferring()) {
      return;
    }
    const dot = entry.isDir ? -1 : entry.name.lastIndexOf(".");
    showDialog({
      title: `Rename ${entry.isDir ? "folder" : "file"}`,
      label: "New name",
      input: entry.name,
      selectTo: dot > 0 ? dot : entry.name.length,
      go: "Rename",
      going: "Renaming…",
      submit: async () => {
        const name = typedName();
        if (name === entry.name) {
          return;
        }
        await bridge().renameEntry(remote, path, entry.name, name);
        const old = joinPath(path, entry.name);
        cache.drop(remote, old);
        window.FolderSizes.drop(remote, old);
        const known = cache.get(remote, path);
        if (known) {
          cache.set(remote, path, known.map((other) => (other.name === entry.name ? { ...other, name } : other)));
        }
        host.refreshFolder(remote, path, name);
      },
    });
  }

  function askNewFolder({ remote, path }) {
    showDialog({
      title: "New folder",
      text: `In ${location(remote, path)}`,
      label: "Folder name",
      input: "New folder",
      go: "Create",
      going: "Creating…",
      submit: async () => {
        const name = typedName();
        const known = await existingNames({ remote, path });
        if (known.has(name.toLowerCase())) {
          throw new Error(`"${name}" already exists in this folder.`);
        }
        await bridge().createFolder(remote, path, name);
        const entry = { name, size: null, modTime: new Date().toISOString(), isDir: true };
        cache.set(remote, path, [...(cache.get(remote, path) || []), entry]);
        host.refreshFolder(remote, path, name);
      },
    });
  }

  function init(callbacks) {
    host = callbacks;
    const stack = $("transfer-stack");
    for (const kind of ["upload", "download", "copy", "move", "open"]) {
      transfers[kind] = new window.TransferPanel(stack, kind, {
        formatBytes,
        onBatchFinished,
        onIdle: () => host.transfersChanged(),
      });
    }
    bridge()?.onOpenedCopyChanged(onCopyChanged);
  }

  ui.form.addEventListener("submit", submitDialog);
  ui.cancel.addEventListener("click", cancelDialog);
  $("browse-dialog-backdrop").addEventListener("click", cancelDialog);
  ui.dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      cancelDialog();
    }
  });

  window.BrowseActions = {
    askDelete,
    askNewFolder,
    askRename,
    copyCompared,
    download,
    init,
    isTransferring,
    openWithApp,
    pickAndPlace,
    pickAndUpload,
    place,
    upload,
    whyNot,
  };
})();
