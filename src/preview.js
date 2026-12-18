(() => {
  const { joinPath, keyOf } = window.BrowseKit;
  const $ = (id) => document.getElementById(id);

  const KINDS = {
    txt: "text",
    pdf: "pdf",
    jpg: "image",
    jpeg: "image",
    png: "image",
    mp3: "audio",
    mp4: "video",
    zip: "archive",
    "7z": "archive",
  };
  const MIME = { pdf: "application/pdf", jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png" };
  const PENDING = { audio: "Connecting…", video: "Connecting…", archive: "Reading the file list…" };
  const MAX_ARCHIVES = 8;

  const ui = {
    dialog: $("preview-dialog"),
    card: $("preview-card"),
    head: $("preview-head"),
    icon: $("preview-icon"),
    title: $("preview-title"),
    path: $("preview-path"),
    meta: $("preview-meta"),
    position: $("preview-position"),
    previous: $("preview-previous"),
    next: $("preview-next"),
    loaderText: $("preview-loader-text"),
    error: $("preview-error"),
    errorText: $("preview-error-text"),
    text: $("preview-text"),
    pdf: $("preview-pdf"),
    image: $("preview-image"),
    video: $("preview-video"),
    audioWrap: $("preview-audio-wrap"),
    audio: $("preview-audio"),
    audioTitle: $("preview-audio-title"),
    audioNote: $("preview-audio-note"),
    archive: $("preview-archive"),
    archiveCrumbs: $("preview-archive-crumbs"),
    archiveSummary: $("preview-archive-summary"),
    archiveList: $("preview-archive-list"),
  };

  const stages = [ui.error, ui.text, ui.pdf, ui.image, ui.video, ui.audioWrap, ui.archive];
  const archives = new Map();
  let session = null;
  let current = null;
  let token = Date.now();
  let blobUrl = "";
  let browsing = null;

  function bridge() {
    return window.rcloneGui;
  }

  function extensionOf(name) {
    const dot = name.lastIndexOf(".");
    return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
  }

  function kindOf(name) {
    return KINDS[extensionOf(name)] || "";
  }

  function supports(entry) {
    return Boolean(entry && !entry.isDir && kindOf(entry.name));
  }

  function isOpen() {
    return session !== null;
  }

  function stopMedia() {
    for (const media of [ui.video, ui.audio]) {
      media.pause();
      if (media.hasAttribute("src")) {
        media.removeAttribute("src");
        media.load();
      }
    }
    ui.audioWrap.classList.remove("is-playing");
  }

  function clearStage() {
    stopMedia();
    for (const stage of stages) {
      stage.classList.add("hidden");
    }
    ui.text.textContent = "";
    ui.pdf.removeAttribute("src");
    ui.image.removeAttribute("src");
    ui.archiveList.replaceChildren();
    browsing = null;
    if (blobUrl) {
      URL.revokeObjectURL(blobUrl);
      blobUrl = "";
    }
  }

  function setPending(text) {
    ui.card.classList.toggle("is-pending", Boolean(text));
    ui.loaderText.textContent = text;
  }

  function showError(message) {
    clearStage();
    setPending("");
    ui.errorText.textContent = message || "rclone couldn't read this file.";
    ui.error.classList.remove("hidden");
  }

  function files() {
    return session.files().filter(supports);
  }

  function fullPath(entry) {
    return joinPath(session.path, keyOf(entry));
  }

  function element(tag, className, text = "") {
    const created = document.createElement(tag);
    created.className = className;
    created.textContent = text;
    return created;
  }

  function icon(id, className) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", className);
    svg.setAttribute("aria-hidden", "true");
    const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
    use.setAttribute("href", `#${id}`);
    svg.append(use);
    return svg;
  }

  function renderHead(entry) {
    const type = session.fileType(entry);
    ui.head.className = `preview-head type-${type.kind}`;
    ui.icon.setAttribute("href", `#${type.icon}`);
    ui.title.textContent = entry.name;
    ui.title.title = entry.name;
    ui.path.textContent = `${session.remote}:${fullPath(entry)}`;
    ui.path.title = ui.path.textContent;
    ui.meta.replaceChildren(element("span", "preview-chip", extensionOf(entry.name).toUpperCase()));
    if (Number.isFinite(entry.size)) {
      ui.meta.append(element("span", "preview-chip", session.formatBytes(entry.size)));
    }
    const list = files();
    const index = list.findIndex((file) => keyOf(file) === keyOf(entry));
    ui.position.textContent = `${index + 1} / ${list.length}`;
    ui.position.classList.toggle("hidden", index < 0 || list.length < 2);
    ui.previous.disabled = index <= 0;
    ui.next.disabled = index < 0 || index >= list.length - 1;
    ui.dialog.classList.toggle("is-single", list.length < 2);
  }

  function decodeText(data) {
    const bytes = new Uint8Array(data);
    if (bytes[0] === 0xff && bytes[1] === 0xfe) {
      return new TextDecoder("utf-16le").decode(bytes);
    }
    if (bytes[0] === 0xfe && bytes[1] === 0xff) {
      return new TextDecoder("utf-16be").decode(bytes);
    }
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    } catch {
      return new TextDecoder("windows-1252").decode(bytes);
    }
  }

  function loadImage(url) {
    return new Promise((resolve, reject) => {
      const image = new Image();
      image.onload = resolve;
      image.onerror = () => reject(new Error("This image is damaged or isn't really an image."));
      image.src = url;
    });
  }

  function play(media, url) {
    const started = token;
    media.onloadeddata = () => {
      if (started === token) {
        setPending("");
      }
    };
    media.onerror = () => {
      if (started === token && media.hasAttribute("src")) {
        showError("This file couldn't be played. It may be damaged, or use a format that isn't supported here.");
      }
    };
    media.src = url;
    media.play().catch(() => {});
  }

  function folderEntries(entries, folder) {
    const prefix = folder ? `${folder}/` : "";
    const found = new Map();
    for (const entry of entries) {
      if (!entry.path.startsWith(prefix) || entry.path === folder) {
        continue;
      }
      const rest = entry.path.slice(prefix.length);
      const slash = rest.indexOf("/");
      const isDir = slash >= 0 || entry.isDir;
      const name = slash < 0 ? rest : rest.slice(0, slash);
      if (isDir) {
        found.set(`${name}/`, { name, isDir });
      } else {
        found.set(name, { ...entry, name });
      }
    }
    return [...found.values()].sort(
      (left, right) =>
        Number(right.isDir) - Number(left.isDir) ||
        left.name.localeCompare(right.name, undefined, { sensitivity: "base", numeric: true }),
    );
  }

  function archiveRow(entry) {
    const type = session.fileType(entry);
    const size = (bytes) => (Number.isFinite(bytes) ? session.formatBytes(bytes) : "—");
    const row = element(entry.isDir ? "button" : "div", `preview-archive-row type-${type.kind}`);
    const tile = element("span", "browse-tile");
    tile.append(icon(type.icon, "icon icon-sm"));
    const name = element("span", "browse-name", entry.name);
    name.title = entry.name;
    row.append(
      tile,
      name,
      element("span", "preview-archive-size", size(entry.size)),
      element("span", "preview-archive-size", size(entry.packed)),
    );
    if (entry.isDir) {
      row.type = "button";
      row.addEventListener("click", () => openFolder(browsing.folder ? `${browsing.folder}/${entry.name}` : entry.name));
    }
    return row;
  }

  function renderCrumbs() {
    const parts = browsing.folder ? browsing.folder.split("/") : [];
    const crumbs = [browsing.name, ...parts].flatMap((label, index) => {
      const crumb = element("button", "browse-crumb", label);
      crumb.type = "button";
      crumb.title = label;
      if (index === parts.length) {
        crumb.classList.add("is-current");
        crumb.setAttribute("aria-current", "page");
      } else {
        crumb.addEventListener("click", () => openFolder(parts.slice(0, index).join("/")));
      }
      if (!index) {
        return [crumb];
      }
      const separator = element("span", "browse-crumb-sep");
      separator.append(icon("i-chevron-right", "icon icon-xs"));
      return [separator, crumb];
    });
    ui.archiveCrumbs.replaceChildren(...crumbs);
    ui.archiveCrumbs.scrollLeft = ui.archiveCrumbs.scrollWidth;
  }

  function renderFolder() {
    const { folder, entries, total } = browsing;
    const list = folderEntries(entries, folder);
    const counts = [`${list.length.toLocaleString()} here`, `${total.toLocaleString()} in total`];
    if (total > entries.length && entries.length) {
      counts.push(`only the first ${entries.length.toLocaleString()} are listed`);
    }
    renderCrumbs();
    ui.archiveSummary.textContent = counts.join(" · ");
    ui.archiveList.replaceChildren(
      ...(list.length
        ? list.map(archiveRow)
        : [element("p", "preview-archive-empty", folder ? "This folder is empty." : "This archive is empty.")]),
    );
    ui.archiveList.scrollTop = 0;
    ui.archiveList.focus({ preventScroll: true });
  }

  function stepHistory(step) {
    const next = browsing.step + step;
    if (next >= 0 && next < browsing.history.length) {
      browsing.step = next;
      browsing.folder = browsing.history[next];
      renderFolder();
    }
  }

  function openFolder(folder) {
    browsing.history.splice(browsing.step + 1, Infinity, folder);
    stepHistory(1);
  }

  async function readArchive(id, entry) {
    const path = fullPath(entry);
    const key = `${session.remote}:${path}\n${entry.size}\n${entry.modTime}`;
    let listing = archives.get(key);
    if (!listing) {
      const { entries, total } = await bridge().previewArchive(id, session.remote, path, entry.size);
      listing = {
        total,
        entries: entries
          .map((item) => ({ ...item, path: item.name.split("/").filter((part) => part && part !== ".").join("/") }))
          .filter((item) => item.path),
      };
    }
    archives.delete(key);
    archives.set(key, listing);
    if (archives.size > MAX_ARCHIVES) {
      archives.delete(archives.keys().next().value);
    }
    return listing;
  }

  async function prepareMedia(id, entry, kind) {
    const url = await bridge().previewStream(id, session.remote, fullPath(entry));
    return () => {
      if (kind === "audio") {
        ui.audioTitle.textContent = entry.name.slice(0, entry.name.lastIndexOf("."));
        ui.audioNote.textContent = session.path.split("/").pop() || session.remote;
        ui.audioWrap.classList.remove("hidden");
        play(ui.audio, url);
      } else {
        ui.video.classList.remove("hidden");
        play(ui.video, url);
      }
    };
  }

  async function prepareArchive(id, entry) {
    const listing = await readArchive(id, entry);
    return () => {
      browsing = { ...listing, name: entry.name, folder: "", history: [""], step: 0 };
      ui.archive.classList.remove("hidden");
      setPending("");
      renderFolder();
    };
  }

  async function prepareFile(id, entry, kind) {
    const data = await bridge().previewFile(id, session.remote, fullPath(entry), entry.size);
    if (kind === "text") {
      return () => {
        ui.text.textContent = decodeText(data);
        ui.text.classList.toggle("is-empty", !data.byteLength);
        ui.text.classList.remove("hidden");
        ui.text.scrollTop = 0;
        ui.text.focus({ preventScroll: true });
        setPending("");
      };
    }
    const url = URL.createObjectURL(new Blob([data], { type: MIME[extensionOf(entry.name)] }));
    if (kind === "image") {
      try {
        await loadImage(url);
      } catch (error) {
        URL.revokeObjectURL(url);
        throw error;
      }
    }
    const stage = kind === "image" ? ui.image : ui.pdf;
    const reveal = () => {
      blobUrl = url;
      stage.src = url;
      stage.classList.remove("hidden");
      setPending("");
    };
    reveal.discard = () => URL.revokeObjectURL(url);
    return reveal;
  }

  function prepare(id, entry) {
    const kind = kindOf(entry.name);
    if (kind === "audio" || kind === "video") {
      return prepareMedia(id, entry, kind);
    }
    return kind === "archive" ? prepareArchive(id, entry) : prepareFile(id, entry, kind);
  }

  async function show(entry) {
    const id = ++token;
    current = keyOf(entry);
    stopMedia();
    ui.error.classList.add("hidden");
    renderHead(entry);
    setPending(PENDING[kindOf(entry.name)] || "Loading…");
    try {
      const reveal = await prepare(id, entry);
      if (id !== token) {
        reveal.discard?.();
        return;
      }
      clearStage();
      reveal();
    } catch (error) {
      if (id === token) {
        showError(error.message);
      }
    }
  }

  function open(entry, context) {
    if (!supports(entry)) {
      return;
    }
    session = context;
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    ui.card.focus({ preventScroll: true });
    void show(entry);
  }

  function close() {
    if (!session) {
      return;
    }
    const { onClose } = session;
    token += 1;
    bridge()
      .closePreview(token)
      .catch(() => {});
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
    setPending("");
    clearStage();
    session = null;
    onClose();
  }

  function step(direction) {
    const list = files();
    const index = list.findIndex((file) => keyOf(file) === current);
    const entry = index < 0 ? null : list[index + direction];
    if (entry) {
      ui.card.focus({ preventScroll: true });
      session.onSelect(keyOf(entry));
      void show(entry);
    }
  }

  $("preview-close").addEventListener("click", close);
  $("preview-backdrop").addEventListener("click", close);
  ui.previous.addEventListener("click", () => step(-1));
  ui.next.addEventListener("click", () => step(1));
  $("preview-retry").addEventListener("click", () => {
    const entry = files().find((file) => keyOf(file) === current);
    if (entry) {
      void show(entry);
    }
  });
  ui.audio.addEventListener("play", () => ui.audioWrap.classList.add("is-playing"));
  for (const type of ["pause", "ended"]) {
    ui.audio.addEventListener(type, () => ui.audioWrap.classList.remove("is-playing"));
  }
  ui.dialog.addEventListener("mouseup", (event) => {
    if (browsing && (event.button === 3 || event.button === 4)) {
      event.preventDefault();
      stepHistory(event.button === 3 ? -1 : 1);
    }
  });
  document.addEventListener("keydown", (event) => {
    if (!session) {
      return;
    }
    const inMedia = event.target === ui.video || event.target === ui.audio;
    if (event.key === "Escape") {
      event.preventDefault();
      close();
    } else if ((event.key === "ArrowLeft" || event.key === "ArrowRight") && !inMedia && !event.altKey) {
      event.preventDefault();
      step(event.key === "ArrowLeft" ? -1 : 1);
    } else if (event.key === "Backspace" && browsing?.folder) {
      event.preventDefault();
      openFolder(browsing.folder.split("/").slice(0, -1).join("/"));
    } else if (event.key === "F5") {
      event.preventDefault();
    }
  });

  window.FilePreview = { open, supports, isOpen };
})();
