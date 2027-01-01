(() => {
  const {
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
    location,
    nextId,
    parentOf,
    plural,
    renderCrumbs,
    sameEntries,
    usage,
  } = window.BrowseKit;

  const SLOW_MS = 180;
  const MARQUEE_THRESHOLD = 4;
  const MARQUEE_EDGE = 36;
  const MARQUEE_SPEED = 22;
  const MAX_HISTORY = 100;

  function bridge() {
    return window.rcloneGui;
  }

  function adds(event) {
    return event.ctrlKey || event.metaKey;
  }

  function swallowClick(buttonDown = false) {
    const swallow = (event) => {
      event.stopPropagation();
      event.preventDefault();
    };
    const release = () => setTimeout(() => window.removeEventListener("click", swallow, true), 60);
    window.addEventListener("click", swallow, { capture: true, once: true });
    if (buttonDown) {
      window.addEventListener("pointerup", release, { capture: true, once: true });
    } else {
      release();
    }
  }

  function ageOf(at) {
    const minutes = Math.floor((Date.now() - at) / 60000);
    if (minutes < 1) {
      return "just now";
    }
    if (minutes < 60) {
      return `${plural(minutes, "minute")} ago`;
    }
    const hours = Math.floor(minutes / 60);
    return hours < 24 ? `${plural(hours, "hour")} ago` : `${plural(Math.floor(hours / 24), "day")} ago`;
  }

  class BrowsePane {
    constructor(host) {
      const template = document.getElementById("browse-pane-template");
      this.host = host;
      this.root = template.content.firstElementChild.cloneNode(true);
      this.ui = {};
      for (const node of this.root.querySelectorAll("[data-ref]")) {
        this.ui[node.dataset.ref] = node;
      }
      Object.assign(this, {
        remote: "",
        path: "",
        entries: [],
        rows: [],
        selected: new Set(),
        anchor: "",
        focus: -1,
        loading: false,
        updating: false,
        token: 0,
        listing: "",
        error: false,
        search: null,
        history: [],
        step: -1,
        before: null,
        sort: { by: "name", descending: false },
      });
      this.bind();
      this.renderSort();
      this.renderToolbar();
    }

    bind() {
      const { ui } = this;
      this.root.addEventListener("pointerdown", () => this.host.activate(this), true);
      this.root.addEventListener("focusin", () => this.host.activate(this));
      ui.remote.addEventListener("change", () => this.open(ui.remote.value, ""));
      ui.up.addEventListener("click", () => this.goUp());
      ui.refresh.addEventListener("click", () => this.refresh());
      ui.bookmark.addEventListener("click", () => this.toggleBookmark());
      ui.bookmarks.addEventListener("click", () => {
        window.Bookmarks.toggleMenu(ui.bookmarks, this.host.remotes(), (remote, path) => this.open(remote, path));
      });
      ui.split.addEventListener("click", () => this.host.toggleSplit());
      ui.cancel.addEventListener("click", () => this.cancelLoading());

      ui.head.addEventListener("click", (event) => {
        const button = event.target.closest("[data-sort]");
        if (button) {
          this.host.sortBy(button.dataset.sort);
        }
      });
      ui.list.addEventListener("click", (event) => this.onClick(event));
      ui.scroll.addEventListener("click", (event) => {
        if (event.target === ui.scroll || event.target === ui.list) {
          this.clearSelection();
        }
      });
      ui.list.addEventListener("dblclick", (event) => {
        const row = event.target.closest(".browse-row");
        if (row && !event.target.closest("button")) {
          this.openEntry(this.rows[Number(row.dataset.index)]);
        }
      });
      ui.list.addEventListener("keydown", (event) => this.onKeydown(event));
      ui.table.addEventListener("contextmenu", (event) => this.onContextMenu(event));
      ui.scroll.addEventListener("pointerdown", (event) => this.onPointerDown(event));
      ui.scroll.addEventListener("scroll", () => this.host.closeMenus());

      ui.search.addEventListener("keydown", (event) => {
        if (event.key === "Enter") {
          event.preventDefault();
          void this.startSearch(ui.search.value);
        } else if (event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          if (this.search) {
            this.leaveSearch();
          }
          ui.search.value = "";
          this.focusList();
        }
      });
      ui["search-stop"].addEventListener("click", () => this.stopSearch());
      ui["search-exit"].addEventListener("click", () => {
        this.leaveSearch();
        this.focusList();
      });
      bridge()?.onSearchResults((batch) => this.addMatches(batch));

      window.Bookmarks.onChange(() => this.renderToolbar());
      window.FolderSizes.onChange(() => this.renderSizes());
      usage.onChange((remote) => {
        if (remote === this.remote) {
          this.renderMeter();
        }
      });
    }

    location(path = this.path) {
      return location(this.remote, path);
    }

    pathOf(entry) {
      return joinPath(this.path, keyOf(entry));
    }

    isReady() {
      return Boolean(this.remote) && !this.loading && !this.error;
    }

    shows(remote, path) {
      return this.remote === remote && this.path === path && !this.search;
    }

    fillRemotes(remotes, encrypted) {
      this.encrypted = encrypted;
      this.ui.remote.replaceChildren(
        ...remotes.map((name) => {
          const option = el("option", "", encrypted.has(name) ? `${name} 🔒` : name);
          option.value = name;
          return option;
        }),
      );
      this.ui.remote.disabled = !remotes.length;
      this.ui.remote.value = this.remote;
      this.renderToolbar();
    }

    showState({ icon: name, title, text = "", action = null, error = false }) {
      const { ui } = this;
      ui.list.replaceChildren();
      this.error = error;
      ui.state.classList.remove("hidden");
      ui.state.classList.toggle("is-error", error);
      ui.state.classList.toggle("is-loading", name === "loading");
      ui["state-icon"].setAttribute("href", `#${name === "loading" ? "i-refresh" : name}`);
      ui["state-title"].textContent = title;
      ui["state-text"].textContent = text;
      ui.cancel.classList.toggle("hidden", name !== "loading");
      ui.retry.classList.toggle("hidden", !action);
      if (action) {
        ui.retry.lastChild.textContent = ` ${action.label}`;
        ui.retry.onclick = action.run;
      }
    }

    hideState() {
      this.error = false;
      this.ui.state.classList.add("hidden");
      this.ui.state.classList.remove("is-loading");
    }

    renderToolbar() {
      const { ui } = this;
      renderCrumbs(ui.crumbs, {
        remote: this.remote,
        path: this.path,
        encrypted: this.encrypted?.has(this.remote),
        onOpen: (path) => {
          if (path !== this.path || this.search) {
            void this.open(this.remote, path);
          }
        },
      });
      const marked = Boolean(this.remote) && window.Bookmarks.has(this.remote, this.path);
      const label = marked ? "Remove bookmark" : "Bookmark this folder";
      ui.up.disabled = !this.remote || !this.path;
      ui.refresh.disabled = !this.remote;
      ui.search.disabled = !this.remote;
      ui.bookmark.disabled = !this.remote;
      ui.bookmark.classList.toggle("is-on", marked);
      ui.bookmark.setAttribute("aria-pressed", String(marked));
      ui.bookmark.setAttribute("aria-label", label);
      ui.bookmark.title = `${label} (Ctrl+D)`;
      this.renderMeter();
    }

    renderMeter() {
      const { meter } = this.ui;
      const known = this.remote ? usage.get(this.remote) : null;
      const { total, used, free, supported } = known?.usage || {};
      const taken = used ?? (Number.isFinite(total) && Number.isFinite(free) ? total - free : null);
      meter.classList.toggle("hidden", !supported || taken === null);
      if (meter.classList.contains("hidden")) {
        return;
      }
      const share = total > 0 ? Math.min(1, taken / total) : null;
      this.ui["meter-text"].textContent =
        share === null ? `${formatBytes(taken)} used` : `${formatBytes(free ?? total - taken)} free`;
      meter.title =
        share === null
          ? `${this.remote} doesn't report a limit`
          : `${formatBytes(taken)} of ${formatBytes(total)} used (${Math.round(share * 100)}%)`;
      this.ui["meter-track"].classList.toggle("hidden", share === null);
      this.ui["meter-bar"].style.width = `${Math.max(2, (share ?? 0) * 100)}%`;
      meter.classList.toggle("is-warning", share >= 0.75 && share < 0.9);
      meter.classList.toggle("is-full", share >= 0.9);
    }

    renderSort() {
      for (const button of this.ui.head.querySelectorAll("[data-sort]")) {
        const active = button.dataset.sort === this.sort.by;
        button.classList.toggle("is-sorted", active);
        button.classList.toggle("is-descending", active && this.sort.descending);
      }
    }

    setSort(sort) {
      this.sort = sort;
      this.renderSort();
      if (this.rows.length) {
        this.applyEntries(this.entries);
      }
    }

    sizeOf(entry) {
      return entry.isDir ? window.FolderSizes.get(this.remote, this.pathOf(entry))?.bytes ?? -1 : entry.size ?? -1;
    }

    sorted(entries) {
      const { by, descending } = this.sort;
      const direction = descending ? -1 : 1;
      const decorated = entries.map((entry) => ({
        entry,
        value: by === "size" ? this.sizeOf(entry) : by === "modified" ? Date.parse(entry.modTime) || 0 : 0,
      }));
      decorated.sort(
        (left, right) =>
          Number(right.entry.isDir) - Number(left.entry.isDir) ||
          direction * (left.value - right.value) ||
          (by === "name" ? direction : 1) *
            (collator.compare(left.entry.name, right.entry.name) || (keyOf(left.entry) < keyOf(right.entry) ? -1 : 1)),
      );
      return decorated.map(({ entry }) => entry);
    }

    createRow(entry, index) {
      const type = fileType(entry);
      const row = el("li", `browse-row type-${type.kind}`);
      row.setAttribute("role", "option");
      row.dataset.index = String(index);
      const hint = entry.isDir || window.FilePreview.supports(entry) ? (entry.isDir ? "open" : "preview") : "open it with its app";
      row.title = `${entry.name} — double-click to ${hint}`;

      const tile = el("span", "browse-tile");
      tile.append(icon(type.icon, "icon icon-sm"));
      const name = el("span", "browse-name");
      const text = el("span", "browse-name-text", entry.name);
      name.append(text);
      if (this.search) {
        const folder = parentOf(keyOf(entry));
        const where = el("span", "browse-name-folder", folder || "in this folder");
        const lines = el("span", "browse-name-lines");
        lines.append(text, where);
        const go = el("button", "browse-reveal");
        go.title = "Open the folder this is in";
        go.setAttribute("aria-label", `Open the folder ${entry.name} is in`);
        go.append(icon("i-folder", "icon icon-sm"));
        go.addEventListener("click", () => this.reveal(this.remote, this.pathOf(entry)));
        name.replaceChildren(lines, go);
      }
      const size = el("span", "browse-col-size");
      this.fillSize(size, entry);
      row.append(tile, name, size, el("span", "browse-modified", formatDate(entry.modTime)));
      return row;
    }

    fillSize(cell, entry) {
      cell.removeAttribute("title");
      if (!entry.isDir) {
        cell.textContent = formatBytes(entry.size ?? Number.NaN);
        return;
      }
      const path = this.pathOf(entry);
      if (window.FolderSizes.isMeasuring(this.remote, path)) {
        const stop = el("button", "browse-measuring");
        stop.title = "Measuring, click to stop";
        stop.setAttribute("aria-label", `Stop measuring ${entry.name}`);
        stop.append(icon("i-refresh", "icon icon-xs"));
        stop.addEventListener("click", () => window.FolderSizes.cancel(this.remote, path));
        cell.replaceChildren(stop);
        return;
      }
      const known = window.FolderSizes.get(this.remote, path);
      cell.textContent = known ? formatBytes(known.bytes) : "—";
      if (known) {
        cell.title = `${plural(known.count, "file")}, measured ${ageOf(known.at)}`;
      }
    }

    renderSizes() {
      if (!this.rows.length) {
        return;
      }
      if (this.sort.by === "size") {
        this.applyEntries(this.entries);
        return;
      }
      const { children } = this.ui.list;
      this.rows.forEach((entry, index) => {
        if (entry.isDir && children[index]) {
          this.fillSize(children[index].querySelector(".browse-col-size"), entry);
        }
      });
      this.host.changed(this);
    }

    applyEntries(entries) {
      const focused = this.rows[this.focus];
      this.entries = entries;
      this.rows = this.sorted(entries);
      const keys = new Set(entries.map(keyOf));
      for (const key of this.selected) {
        if (!keys.has(key)) {
          this.selected.delete(key);
        }
      }
      if (!keys.has(this.anchor)) {
        this.anchor = "";
      }
      this.focus = focused ? this.rows.findIndex((entry) => keyOf(entry) === keyOf(focused)) : -1;
      if (!entries.length) {
        this.showEmpty();
        this.syncSelection();
        return;
      }
      this.hideState();
      const fragment = document.createDocumentFragment();
      this.rows.forEach((entry, index) => fragment.append(this.createRow(entry, index)));
      this.ui.list.replaceChildren(fragment);
      this.syncSelection();
    }

    showEmpty() {
      if (!this.search) {
        this.showState({ icon: "i-folder", title: "This folder is empty", text: "Upload files or drop them here to add some." });
      } else if (this.search.running) {
        this.showState({ icon: "i-search", title: "Searching…", text: this.location() });
      } else if (this.search.error) {
        this.showState({
          icon: "i-search",
          title: "The search didn't work",
          text: this.search.error,
          action: { label: "Try again", run: () => this.startSearch(this.search.query) },
          error: true,
        });
      } else {
        this.showState({
          icon: "i-search",
          title: "Nothing found",
          text: `No names match “${this.search.query}” in this folder or the folders inside it.`,
        });
      }
    }

    syncSelection() {
      const { children } = this.ui.list;
      for (let index = 0; index < children.length; index += 1) {
        const row = children[index];
        const selected = this.selected.has(keyOf(this.rows[index]));
        row.classList.toggle("is-selected", selected);
        row.setAttribute("aria-selected", String(selected));
        row.classList.toggle("is-focus", index === this.focus);
      }
      this.host.changed(this);
    }

    selectedEntries() {
      return this.rows.filter((entry) => this.selected.has(keyOf(entry)));
    }

    selection() {
      const selected = this.selectedEntries();
      const folders = this.search ? selected.filter((entry) => entry.isDir) : [];
      const entries = selected.filter((entry) => !folders.some((folder) => keyOf(entry).startsWith(`${keyOf(folder)}/`)));
      return {
        remote: this.remote,
        path: this.path,
        entries,
        items: entries.map((entry) => ({ name: keyOf(entry), isDir: entry.isDir })),
      };
    }

    clearSelection() {
      this.selected.clear();
      this.syncSelection();
    }

    showListing(path, entries, { resetScroll = false, select = "" } = {}) {
      this.path = path;
      this.host.moved(this);
      this.renderToolbar();
      this.applyEntries(entries);
      if (resetScroll) {
        this.ui.scroll.scrollTop = 0;
      }
      if (select) {
        this.selectName(select);
      }
    }

    selectName(key, block = "nearest") {
      const index = this.rows.findIndex((entry) => keyOf(entry) === key);
      if (index >= 0) {
        this.selectOnly(index);
        this.ui.list.children[index].scrollIntoView({ block });
      }
    }

    record() {
      const current = this.history[this.step];
      if (current?.remote === this.remote && current.path === this.path) {
        return;
      }
      this.history = [...this.history.slice(0, this.step + 1), { remote: this.remote, path: this.path }].slice(-MAX_HISTORY);
      this.step = this.history.length - 1;
    }

    goHistory(direction) {
      const target = this.history[this.step + direction];
      if (!target) {
        return;
      }
      const { step } = this;
      void this.open(target.remote, target.path, { record: false });
      this.step = step + direction;
    }

    stopListing() {
      if (this.listing) {
        bridge()
          .cancelScan(this.listing)
          .catch(() => {});
        this.listing = "";
      }
    }

    cancelLoading() {
      if (!this.loading) {
        return;
      }
      this.token += 1;
      this.stopListing();
      this.finishLoading();
      const { before } = this;
      if (before) {
        Object.assign(this, { remote: before.remote, history: before.history, step: before.step });
        this.ui.remote.value = this.remote;
        this.showListing(before.path, before.entries);
        return;
      }
      this.showState({
        icon: "i-folder",
        title: "Loading stopped",
        text: this.location(),
        action: { label: "Try again", run: () => this.refresh() },
      });
      this.host.changed(this);
    }

    finishLoading() {
      this.loading = false;
      this.updating = false;
      this.ui.refresh.classList.remove("is-spinning");
    }

    async open(remote, path = "", { keepSelection = false, select = "", record = true } = {}) {
      if (!remote) {
        return;
      }
      const searching = Boolean(this.search);
      if (this.isReady() && !searching) {
        const { history, step, entries } = this;
        this.before = { remote: this.remote, path: this.path, history, step, entries };
      }
      this.endSearch();
      this.stopListing();
      const token = ++this.token;
      const sameFolder = remote === this.remote && path === this.path && !searching;
      this.remote = remote;
      this.path = path;
      if (record) {
        this.record();
      }
      if (!keepSelection || !sameFolder) {
        this.selected.clear();
        this.anchor = "";
        this.focus = -1;
      }
      this.ui.remote.value = remote;
      void usage.load(remote);
      const cached = cache.get(remote, path);
      if (cached) {
        this.loading = false;
        this.showListing(path, cached, { resetScroll: !sameFolder, select });
      } else {
        this.loading = true;
        this.entries = [];
        this.rows = [];
        this.renderToolbar();
      }
      this.updating = true;
      this.host.changed(this);
      this.ui.refresh.classList.add("is-spinning");
      const slow = setTimeout(() => {
        if (token === this.token && this.loading) {
          this.showState({ icon: "loading", title: "Loading…", text: this.location() });
        }
      }, SLOW_MS);
      const id = nextId("list");
      this.listing = id;
      try {
        const listing = await bridge().listDir(id, remote, path);
        cache.set(remote, listing.path, listing.entries);
        window.SignIns.markOk(remote);
        if (listing.path !== path) {
          cache.drop(remote, path);
        }
        if (token !== this.token) {
          return;
        }
        this.loading = false;
        if (!cached || listing.path !== path || !sameEntries(cached, listing.entries)) {
          this.showListing(listing.path, listing.entries, {
            resetScroll: !sameFolder && !cached,
            select: cached && this.selected.size ? "" : select,
          });
        }
      } catch (error) {
        if (token !== this.token) {
          return;
        }
        window.SignIns.recheck(remote);
        cache.drop(remote, path);
        this.entries = [];
        this.rows = [];
        this.selected.clear();
        this.host.moved(this);
        this.showState({
          icon: "i-cloud",
          title: `Couldn't open ${this.location()}`,
          text: error.message || "rclone returned an error.",
          action: { label: "Try again", run: () => this.refresh() },
          error: true,
        });
      } finally {
        clearTimeout(slow);
        if (token === this.token) {
          this.listing = "";
          this.finishLoading();
          this.host.changed(this);
        }
      }
    }

    refresh() {
      if (this.search) {
        return this.startSearch(this.search.query);
      }
      return this.open(this.remote, this.path, { keepSelection: true });
    }

    goUp() {
      if (this.search) {
        this.leaveSearch();
      } else if (this.path) {
        void this.open(this.remote, parentOf(this.path), { select: baseOf(this.path) });
      }
    }

    reveal(remote, path) {
      return this.open(remote, parentOf(path), { select: baseOf(path) }).then(() => this.focusList());
    }

    openEntry(entry) {
      if (entry?.isDir) {
        void this.open(this.remote, this.pathOf(entry));
      } else if (entry) {
        this.host.openFile(this, entry);
      }
    }

    toggleBookmark() {
      if (this.remote) {
        window.Bookmarks.toggle(this.remote, this.path);
      }
    }

    async startSearch(text) {
      const query = text.trim();
      if (!this.remote) {
        return;
      }
      if (!query) {
        if (this.search) {
          this.leaveSearch();
        }
        return;
      }
      this.stopSearch();
      this.stopListing();
      this.token += 1;
      this.finishLoading();
      const search = { id: nextId("search"), query, running: true, scanned: 0, limited: false, stopped: false, warning: "", error: "" };
      this.search = search;
      this.ui.search.value = query;
      this.selected.clear();
      this.anchor = "";
      this.focus = -1;
      this.applyEntries([]);
      this.renderSearch();
      try {
        const result = await bridge().searchRemote(search.id, this.remote, this.path, query);
        Object.assign(search, { ...result, stopped: result.cancelled });
      } catch (error) {
        search.error = error.message;
      }
      search.running = false;
      if (this.search === search) {
        if (!this.entries.length) {
          this.applyEntries([]);
        }
        this.renderSearch();
        this.host.changed(this);
      }
    }

    addMatches({ id, items, scanned }) {
      if (this.search?.id !== id) {
        return;
      }
      this.search.scanned = Math.max(scanned, this.search.scanned);
      if (items.length) {
        this.applyEntries([...this.entries, ...items]);
      }
      this.renderSearch();
    }

    renderSearch() {
      const { ui, search } = this;
      ui["search-bar"].classList.toggle("hidden", !search);
      if (!search) {
        return;
      }
      const found = this.entries.length === 1 ? "1 match" : `${this.entries.length.toLocaleString()} matches`;
      const parts = [`${found} for “${search.query}”`];
      if (search.running) {
        parts.push(`${plural(search.scanned, "item")} checked`);
      } else if (search.limited) {
        parts.push("only the first ones are shown");
      } else if (search.stopped) {
        parts.push("stopped early");
      }
      if (search.warning) {
        parts.push(`some folders couldn't be read: ${search.warning}`);
      }
      ui["search-text"].textContent = parts.join(" · ");
      ui["search-text"].title = ui["search-text"].textContent;
      ui["search-bar"].classList.toggle("is-running", search.running);
      ui["search-stop"].classList.toggle("hidden", !search.running);
    }

    stopSearch() {
      if (this.search?.running) {
        bridge()
          .cancelScan(this.search.id)
          .catch(() => {});
      }
    }

    endSearch() {
      if (this.search) {
        this.stopSearch();
        this.search = null;
        this.ui.search.value = "";
        this.renderSearch();
      }
    }

    leaveSearch() {
      void this.open(this.remote, this.path);
    }

    clear() {
      this.endSearch();
      this.stopListing();
      this.finishLoading();
      this.token += 1;
      this.selected.clear();
      Object.assign(this, { remote: "", path: "", entries: [], rows: [], before: null, history: [], step: -1 });
      this.renderToolbar();
    }

    removeMatches(remote, paths) {
      if (this.remote === remote && this.search) {
        this.applyEntries(this.entries.filter((entry) => !paths.some((path) => isInside(this.pathOf(entry), path))));
        this.renderSearch();
      }
    }

    selectOnly(index) {
      const entry = this.rows[index];
      this.selected = new Set(entry ? [keyOf(entry)] : []);
      this.anchor = entry ? keyOf(entry) : "";
      this.focus = index;
      this.syncSelection();
    }

    selectRange(to, additive) {
      const from = this.rows.findIndex((entry) => keyOf(entry) === this.anchor);
      const [start, end] = from <= to ? [Math.max(0, from), to] : [to, from];
      if (!additive) {
        this.selected.clear();
      }
      for (let index = start; index <= end; index += 1) {
        this.selected.add(keyOf(this.rows[index]));
      }
      this.focus = to;
      this.syncSelection();
    }

    selectAll() {
      this.selected = new Set(this.rows.map(keyOf));
      this.syncSelection();
    }

    onClick(event) {
      const row = event.target.closest(".browse-row");
      if (!row || event.target.closest("button")) {
        return;
      }
      const index = Number(row.dataset.index);
      const key = keyOf(this.rows[index]);
      if (event.shiftKey && this.anchor) {
        this.selectRange(index, adds(event));
      } else if (adds(event)) {
        if (!this.selected.delete(key)) {
          this.selected.add(key);
        }
        this.anchor = key;
        this.focus = index;
        this.syncSelection();
      } else {
        this.selectOnly(index);
      }
      this.focusList();
    }

    moveFocus(step, extend) {
      if (!this.rows.length) {
        return;
      }
      const current = this.focus < 0 ? (step > 0 ? -1 : this.rows.length) : this.focus;
      const next = Math.max(0, Math.min(this.rows.length - 1, current + step));
      if (extend) {
        this.anchor ||= keyOf(this.rows[Math.max(0, Math.min(this.rows.length - 1, current))]);
        this.selectRange(next, false);
      } else {
        this.selectOnly(next);
      }
      this.ui.list.children[next]?.scrollIntoView({ block: "nearest" });
    }

    focusList() {
      this.ui.list.focus({ preventScroll: true });
    }

    onKeydown(event) {
      if (event.target !== this.ui.list || event.altKey) {
        return;
      }
      const page = Math.max(1, Math.floor(this.ui.scroll.clientHeight / 48) - 1);
      const steps = {
        ArrowDown: 1,
        ArrowUp: -1,
        PageDown: page,
        PageUp: -page,
        Home: -this.rows.length,
        End: this.rows.length,
      };
      if (steps[event.key] !== undefined) {
        event.preventDefault();
        this.moveFocus(steps[event.key], event.shiftKey);
      } else if (event.key === "Enter") {
        event.preventDefault();
        this.openEntry(this.rows[this.focus]);
      } else if (event.key === "Delete") {
        event.preventDefault();
        this.host.remove(this);
      } else if (event.key === "F2") {
        event.preventDefault();
        this.host.rename(this);
      } else if (event.key.toLowerCase() === "a" && adds(event)) {
        event.preventDefault();
        this.selectAll();
      } else if (event.key === "Escape" && this.selected.size) {
        event.stopPropagation();
        this.clearSelection();
      } else if (event.key === "Escape" && this.search) {
        this.leaveSearch();
      }
    }

    onContextMenu(event) {
      event.preventDefault();
      if (!this.isReady()) {
        return;
      }
      let row = event.target.closest(".browse-row");
      let { clientX, clientY } = event;
      if (event.target === this.ui.list && event.button !== 2 && this.focus >= 0) {
        row = this.ui.list.children[this.focus];
        const box = row.getBoundingClientRect();
        clientX = box.left + 60;
        clientY = box.top + box.height / 2;
      }
      if (row) {
        const index = Number(row.dataset.index);
        if (!this.selected.has(keyOf(this.rows[index]))) {
          this.selectOnly(index);
        }
      } else {
        this.clearSelection();
      }
      this.host.openMenu(this, clientX, clientY);
    }

    folderRowAt(element) {
      const row = element?.closest(".browse-row");
      const entry = row && this.ui.list.contains(row) ? this.rows[Number(row.dataset.index)] : null;
      return entry?.isDir ? { row, entry } : null;
    }

    onPointerDown(event) {
      const { scroll } = this.ui;
      const box = scroll.getBoundingClientRect();
      const inside = event.clientX < box.left + scroll.clientWidth && event.clientY < box.top + scroll.clientHeight;
      if (event.button !== 0 || !inside || !this.rows.length || event.target.closest("button")) {
        return;
      }
      const row = event.target.closest(".browse-row");
      if (row) {
        const index = Number(row.dataset.index);
        const onName = event.target.closest(".browse-tile, .browse-name-text");
        if (onName || this.host.isSplit() || this.selected.has(keyOf(this.rows[index]))) {
          this.host.startDrag(this, event, index);
          return;
        }
      }
      this.startMarquee(event);
    }

    startMarquee(event) {
      const { scroll, list, table } = this.ui;
      const origin = { x: event.clientX, y: event.clientY };
      const pointer = { ...origin };
      const base = new Set(this.selected);
      const { anchor } = this;
      const mode = adds(event) ? "toggle" : event.shiftKey ? "add" : "replace";
      const toContent = (x, y) => {
        const box = scroll.getBoundingClientRect();
        return {
          x: Math.max(0, Math.min(x - box.left, scroll.clientWidth)),
          y: Math.max(0, Math.min(y - box.top + scroll.scrollTop, scroll.scrollHeight)),
        };
      };
      const start = toContent(origin.x, origin.y);
      let marquee = null;
      let frame = 0;
      let shown = "";

      const step = () => {
        frame = requestAnimationFrame(step);
        const box = scroll.getBoundingClientRect();
        const above = box.top + MARQUEE_EDGE - pointer.y;
        const below = pointer.y - (box.bottom - MARQUEE_EDGE);
        const past = Math.max(above, below, 0) / MARQUEE_EDGE;
        if (past) {
          scroll.scrollTop += Math.min(past, 1.5) * MARQUEE_SPEED * (above > below ? -1 : 1);
        }
        const end = toContent(pointer.x, pointer.y);
        const top = Math.min(start.y, end.y);
        const bottom = Math.max(start.y, end.y);
        Object.assign(marquee.style, {
          left: `${Math.min(start.x, end.x)}px`,
          top: `${top}px`,
          width: `${Math.abs(start.x - end.x)}px`,
          height: `${bottom - top}px`,
        });
        const height = list.offsetHeight / this.rows.length;
        const first = Math.max(0, Math.floor((top - list.offsetTop) / height));
        const last = Math.min(this.rows.length - 1, Math.floor((bottom - list.offsetTop) / height));
        const key = `${first}-${last}`;
        if (key === shown) {
          return;
        }
        shown = key;
        const hits = this.rows.slice(first, last + 1).map(keyOf);
        const next = new Set(mode === "replace" ? [] : base);
        for (const hit of hits) {
          if (mode === "toggle" && base.has(hit)) {
            next.delete(hit);
          } else {
            next.add(hit);
          }
        }
        this.selected = next;
        this.focus = hits.length ? (end.y >= start.y ? last : first) : -1;
        this.anchor = this.focus < 0 ? "" : keyOf(this.rows[this.focus]);
        this.syncSelection();
      };

      const finish = (cancelled, buttonDown = false) => {
        window.removeEventListener("pointermove", onMove, true);
        window.removeEventListener("pointerup", onUp, true);
        window.removeEventListener("pointercancel", onCancel, true);
        window.removeEventListener("keydown", onKey, true);
        window.removeEventListener("blur", onCancel);
        if (!marquee) {
          return;
        }
        cancelAnimationFrame(frame);
        marquee.remove();
        table.classList.remove("is-selecting");
        if (cancelled) {
          this.selected = base;
          this.anchor = anchor;
          this.syncSelection();
        }
        this.focusList();
        swallowClick(buttonDown);
      };
      const onMove = (move) => {
        pointer.x = move.clientX;
        pointer.y = move.clientY;
        if (!marquee && Math.hypot(pointer.x - origin.x, pointer.y - origin.y) >= MARQUEE_THRESHOLD) {
          marquee = el("div", "browse-marquee");
          scroll.append(marquee);
          table.classList.add("is-selecting");
          step();
        }
      };
      const onUp = () => finish(false);
      const onCancel = () => finish(true);
      const onKey = (key) => {
        if (key.key === "Escape") {
          key.preventDefault();
          key.stopPropagation();
          finish(true, true);
        }
      };
      window.addEventListener("pointermove", onMove, true);
      window.addEventListener("pointerup", onUp, true);
      window.addEventListener("pointercancel", onCancel, true);
      window.addEventListener("keydown", onKey, true);
      window.addEventListener("blur", onCancel);
    }

    showDrop(text) {
      this.ui.drop.classList.toggle("hidden", !text);
      this.ui["drop-text"].textContent = text || "";
    }
  }

  window.BrowsePane = BrowsePane;
  window.BrowsePane.swallowClick = swallowClick;
})();
