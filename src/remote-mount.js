(() => {
  const { plural } = window.BrowseKit;
  const $ = (id) => document.getElementById(id);
  const ui = {
    card: $("rm-mount"),
    state: $("rm-mount-state"),
    form: $("rm-mount-form"),
    letterField: $("rm-mount-letter-field"),
    letter: $("rm-mount-letter"),
    folderField: $("rm-mount-folder-field"),
    folder: $("rm-mount-folder"),
    pick: $("rm-mount-pick"),
    cache: $("rm-mount-cache"),
    readOnly: $("rm-mount-readonly"),
    go: $("rm-mount-go"),
    active: $("rm-mount-active"),
    detail: $("rm-mount-detail"),
    open: $("rm-mount-open"),
    stop: $("rm-mount-stop"),
    confirm: $("rm-mount-confirm"),
    confirmText: $("rm-mount-confirm-text"),
    keep: $("rm-mount-keep"),
    force: $("rm-mount-force"),
    problem: $("rm-mount-problem"),
    problemText: $("rm-mount-problem-text"),
    winfsp: $("rm-mount-winfsp"),
    again: $("rm-mount-again"),
    message: $("rm-mount-message"),
  };
  const CACHE_NAMES = { off: "no file cache", minimal: "small file cache", writes: "caches changes", full: "caches everything" };
  const LOST_MS = 9000;

  let drives = null;
  let remote = null;
  let working = null;

  function mountOf(name) {
    return drives?.mounts.find((mount) => mount.remote === name) || null;
  }

  function isLetter(place) {
    return place.length === 2 && place.endsWith(":");
  }

  function announce() {
    document.dispatchEvent(new CustomEvent("remote-use-changed"));
  }

  function say(text, tone = "is-error") {
    ui.message.textContent = text;
    ui.message.className = `rm-message ${tone}`;
    ui.message.classList.toggle("hidden", !text);
  }

  function ask(pending) {
    ui.confirm.classList.toggle("hidden", !pending);
    if (pending) {
      const files = `${plural(pending, "file")} ${pending === 1 ? "is" : "are"}`;
      ui.confirmText.textContent = `${files} still uploading. If you unmount now, the upload continues the next time you mount ${remote}.`;
      ui.keep.focus();
    }
  }

  function renderPlaces() {
    const folders = Boolean(drives.root);
    ui.letterField.classList.toggle("hidden", folders);
    ui.folderField.classList.toggle("hidden", !folders);
    if (folders) {
      ui.folder.placeholder = `${drives.root}/${remote}`;
      return;
    }
    const before = ui.letter.value;
    ui.letter.replaceChildren(...drives.letters.map((letter) => new Option(letter, letter)));
    if (drives.letters.includes(before)) {
      ui.letter.value = before;
    }
  }

  function describe(mount) {
    const access = mount.readOnly ? "read-only" : "read and write";
    return `${access}, ${CACHE_NAMES[mount.cacheMode]}`;
  }

  function render() {
    ui.card.classList.toggle("hidden", !remote || !drives?.supported);
    if (!remote || !drives) {
      return;
    }
    const mount = mountOf(remote);
    const busy = working === remote;
    const blocked = Boolean(drives.problem) && !mount;
    ui.state.textContent = mount ? `Mounted on ${mount.place}` : "Use this remote like a normal drive";
    ui.card.classList.toggle("is-on", Boolean(mount));
    ui.form.classList.toggle("hidden", Boolean(mount) || blocked);
    ui.active.classList.toggle("hidden", !mount);
    ui.problem.classList.toggle("hidden", !blocked);
    ui.problemText.textContent = drives.problem || "";
    ui.winfsp.classList.toggle("hidden", !drives.needsWinfsp);
    renderPlaces();
    if (mount) {
      ui.detail.textContent = describe(mount);
      ui.open.lastChild.textContent = isLetter(mount.place) ? "Open in Explorer" : "Open folder";
    }
    ui.go.textContent = busy ? "Mounting…" : "Mount";
    ui.go.disabled = Boolean(working) || (!drives.root && !drives.letters.length);
    ui.stop.disabled = Boolean(working);
    ui.force.disabled = Boolean(working);
    for (const input of [ui.letter, ui.folder, ui.pick, ui.cache, ui.readOnly]) {
      input.disabled = busy;
    }
  }

  function accept(next) {
    drives = next;
    render();
    announce();
  }

  async function load() {
    try {
      accept(await window.rcloneGui.getDrives());
    } catch {
      drives = null;
      render();
    }
  }

  async function work(task) {
    const name = remote;
    if (!name || working) {
      return;
    }
    working = name;
    say("");
    render();
    let failure = "";
    try {
      await task(name);
    } catch (error) {
      failure = error.message || "Something went wrong.";
    }
    working = null;
    render();
    if (failure && remote === name) {
      say(failure);
    }
  }

  function mount() {
    return work(async (name) => {
      const place = drives.root ? ui.folder.value : ui.letter.value;
      const request = { remote: name, place, cacheMode: ui.cache.value, readOnly: ui.readOnly.checked };
      accept(await window.rcloneGui.mountRemote(request));
    });
  }

  function unmount(force) {
    return work(async (name) => {
      const result = await window.rcloneGui.unmountRemote(name, force);
      accept(result.drives);
      if (remote === name) {
        ask(result.pending);
      }
    });
  }

  function show(name) {
    if (remote !== name) {
      say("");
      ask(0);
      ui.folder.value = "";
    }
    remote = name;
    render();
    void load();
  }

  function hide() {
    remote = null;
    render();
  }

  function badge(name) {
    const mount = mountOf(name);
    if (!mount) {
      return null;
    }
    return { text: isLetter(mount.place) ? mount.place : "Mounted", title: `Mounted on ${mount.place}` };
  }

  function lost({ remote: name, place, message }) {
    if (remote === name) {
      ask(0);
      say(`${place} was disconnected. ${message}`);
    }
    window.Toast.show({
      key: `drive-${name}`,
      title: `${place} was disconnected`,
      text: `${name}: ${message}`,
      tone: "error",
      duration: LOST_MS,
    });
  }

  ui.form.addEventListener("submit", (event) => {
    event.preventDefault();
    void mount();
  });
  ui.pick.addEventListener("click", async () => {
    const folder = await window.rcloneGui.pickFolder().catch(() => null);
    if (folder) {
      ui.folder.value = folder;
    }
  });
  ui.open.addEventListener("click", () => {
    const place = mountOf(remote)?.place;
    if (place) {
      window.rcloneGui.showInFolder(isLetter(place) ? `${place}\\` : place).catch((error) => say(error.message));
    }
  });
  ui.stop.addEventListener("click", () => void unmount(false));
  ui.force.addEventListener("click", () => {
    ask(0);
    void unmount(true);
  });
  ui.keep.addEventListener("click", () => ask(0));
  ui.winfsp.addEventListener("click", () => {
    window.rcloneGui.openWinfspPage().catch((error) => say(error.message));
  });
  ui.again.addEventListener("click", () => void load());

  window.rcloneGui?.onDrivesChanged((event) => {
    if (event) {
      lost(event);
    }
    void load();
  });

  window.RemoteMount = { badge, hide, load, show };
})();
