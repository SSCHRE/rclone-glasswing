(() => {
  const { el, fileType, formatBytes, icon, joinPath, location, nextId, plural, renderCrumbs } = window.BrowseKit;
  const $ = (id) => document.getElementById(id);
  const ui = {
    dialog: $("space-dialog"),
    crumbs: $("space-crumbs"),
    status: $("space-status"),
    list: $("space-list"),
    stop: $("space-stop"),
    browse: $("space-browse"),
    close: $("space-close"),
  };
  let scan = null;

  function bridge() {
    return window.rcloneGui;
  }

  function fullPath() {
    return joinPath(scan.base, scan.path);
  }

  function renderStatus() {
    const total = `${plural(scan.files, "file")} · ${formatBytes(scan.bytes)}`;
    if (scan.error) {
      ui.status.textContent = scan.error;
    } else if (scan.running) {
      ui.status.textContent = scan.files ? `Scanning… ${total} so far` : "Scanning…";
    } else if (scan.cancelled) {
      ui.status.textContent = `Stopped early. Showing what was found so far: ${total}`;
    } else {
      ui.status.textContent = scan.warning ? `${total} in total. ${scan.warning}` : `${total} in total`;
    }
    ui.status.classList.toggle("is-error", Boolean(scan.error));
    ui.status.classList.toggle("is-running", scan.running);
    ui.stop.classList.toggle("hidden", !scan.running);
  }

  function row({ name, bytes, count, isDir, muted }, total, largest) {
    const type = fileType({ name, isDir });
    const line = el(isDir ? "button" : "div", `space-row type-${muted ? "file" : type.kind}`);
    const tile = el("span", "browse-tile");
    tile.append(icon(muted ? "i-file" : type.icon, "icon icon-sm"));
    const text = el("span", "space-name", name);
    text.title = name;
    const track = el("span", "space-track");
    const bar = el("span", "space-bar");
    bar.style.width = `${largest ? Math.max(1, (bytes / largest) * 100) : 0}%`;
    track.append(bar);
    const share = total ? (bytes / total) * 100 : 0;
    line.append(
      tile,
      text,
      track,
      el("span", "space-size", formatBytes(bytes)),
      el("span", "space-share", share > 0 && share < 1 ? "<1%" : `${Math.round(share)}%`),
      el("span", "space-count", isDir ? plural(count, "file") : ""),
    );
    if (isDir) {
      line.addEventListener("click", () => goTo(joinPath(scan.path, name)));
    }
    return line;
  }

  function renderLevel(level) {
    if (!level || !(level.folders.length + level.files.length)) {
      const text = scan.running ? "Nothing found here yet." : "There are no files in here.";
      ui.list.replaceChildren(el("p", "space-empty", scan.error ? "" : text));
      return;
    }
    const rows = [
      ...level.folders.map((folder) => ({ ...folder, isDir: true })),
      ...level.files.map((file) => ({ ...file, isDir: false })),
    ];
    if (level.otherCount) {
      rows.push({ name: `${plural(level.otherCount, "smaller file")}`, bytes: level.otherBytes, isDir: false, muted: true });
    }
    rows.sort((left, right) => right.bytes - left.bytes);
    ui.list.replaceChildren(...rows.map((item) => row(item, level.bytes, rows[0].bytes)));
  }

  async function refresh() {
    const current = scan;
    const { path } = current;
    const level = await bridge()
      .spaceLevel(current.id, path)
      .catch(() => null);
    if (scan === current && current.path === path) {
      const { scrollTop } = ui.list;
      renderLevel(level);
      ui.list.scrollTop = scrollTop;
    }
  }

  function goTo(path) {
    scan.path = path;
    renderCrumbs(ui.crumbs, {
      remote: location(scan.remote, scan.base),
      path,
      onOpen: (target) => {
        if (target !== scan.path) {
          goTo(target);
        }
      },
    });
    ui.list.scrollTop = 0;
    void refresh();
  }

  async function open(remote, base, onBrowse) {
    const current = { id: nextId("space"), remote, base, path: "", running: true, files: 0, bytes: 0, onBrowse };
    scan = current;
    ui.list.replaceChildren();
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    ui.close.focus();
    renderStatus();
    goTo("");
    try {
      const result = await bridge().scanSpace(current.id, remote, base);
      Object.assign(current, result);
      window.FolderSizes.add(
        remote,
        result.folders.map((folder) => ({ ...folder, path: joinPath(base, folder.name) })),
      );
    } catch (error) {
      current.error = error.message;
    }
    current.running = false;
    if (scan === current) {
      renderStatus();
      void refresh();
    }
  }

  function close() {
    if (!scan) {
      return;
    }
    bridge()
      .releaseSpace(scan.id)
      .catch(() => {});
    scan = null;
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
  }

  bridge()?.onSpaceProgress(({ id, files, bytes }) => {
    if (scan?.id === id && scan.running) {
      Object.assign(scan, { files, bytes });
      renderStatus();
      void refresh();
    }
  });
  ui.close.addEventListener("click", close);
  $("space-backdrop").addEventListener("click", close);
  ui.stop.addEventListener("click", () => {
    bridge()
      .cancelScan(scan.id)
      .catch(() => {});
  });
  ui.browse.addEventListener("click", () => {
    const { remote, onBrowse } = scan;
    const path = fullPath();
    close();
    onBrowse(remote, path);
  });
  ui.dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      close();
    }
  });

  window.SpaceView = { open };
})();
