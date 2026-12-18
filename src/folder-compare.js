(() => {
  const { baseOf, collator, el, icon, joinPath, location, nextId, parentOf, plural } = window.BrowseKit;
  const PAGE = 500;
  const KINDS = {
    different: "Different",
    left: "Only on the left",
    right: "Only on the right",
    error: "Couldn't check",
    same: "The same",
  };
  const $ = (id) => document.getElementById(id);
  const ui = {
    dialog: $("compare-dialog"),
    card: $("compare-card"),
    subtitle: $("compare-subtitle"),
    left: $("compare-left"),
    right: $("compare-right"),
    method: $("compare-method"),
    oneWay: $("compare-one-way"),
    vaultNote: $("compare-vault-note"),
    progress: $("compare-progress"),
    chips: $("compare-chips"),
    note: $("compare-note"),
    verdict: $("compare-verdict"),
    verdictIcon: $("compare-verdict-icon"),
    verdictTitle: $("compare-verdict-title"),
    verdictText: $("compare-verdict-text"),
    list: $("compare-list"),
    more: $("compare-more"),
    fixes: $("compare-fixes"),
    stop: $("compare-stop"),
    options: $("compare-options"),
    close: $("compare-close"),
    start: $("compare-start"),
  };
  const tasks = new Set();
  let task = null;
  let visible = false;

  function bridge() {
    return window.rcloneGui;
  }

  function pathOf(side) {
    return location(side.remote, side.path);
  }

  function total(counts) {
    return Object.values(counts).reduce((sum, count) => sum + count, 0);
  }

  function elapsed() {
    const seconds = Math.floor(((task.finishedAt || Date.now()) - task.startedAt) / 1000);
    return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
  }

  function summary(counts) {
    const parts = [
      [counts.left, "only on the left"],
      [counts.right, "only on the right"],
      [counts.different, "different"],
      [counts.error, "couldn't be checked"],
    ];
    return (
      parts
        .filter(([count]) => count)
        .map(([count, text]) => `${count.toLocaleString()} ${text}`)
        .join(", ") || "Both folders match"
    );
  }

  function usesVault() {
    return task.isEncrypted(task.left.remote) || task.isEncrypted(task.right.remote);
  }

  function reset() {
    Object.assign(task, {
      lists: { same: [], different: [], left: [], right: [], error: [] },
      counts: { same: 0, different: 0, left: 0, right: 0, error: 0 },
      filters: new Set(["different", "left", "right", "error"]),
      shown: PAGE,
      message: "",
      sizeOnly: false,
      cancelled: false,
      finishedAt: 0,
    });
  }

  function renderRows() {
    const rows = [...task.filters]
      .flatMap((kind) => task.lists[kind].map((path) => ({ kind, path })))
      .sort((left, right) => collator.compare(left.path, right.path));
    ui.list.replaceChildren(
      ...rows.slice(0, task.shown).map(({ kind, path }) => {
        const row = el("div", "compare-row");
        row.dataset.kind = kind;
        const name = el("span", "compare-name");
        name.title = path;
        const folder = parentOf(path);
        if (folder) {
          name.append(el("span", "compare-folder", `${folder}/`));
        }
        name.append(baseOf(path));
        row.append(el("span", "compare-dot"), name, el("span", "compare-kind", KINDS[kind]));
        for (const side of ["left", "right"]) {
          if (kind === "left" || kind === "right" ? kind === side : true) {
            const show = el("button", "compare-show", side === "left" ? "Show left" : "Show right");
            show.addEventListener("click", () => {
              const { onShow } = task;
              const place = task[side];
              close();
              onShow(place.pane, place.remote, joinPath(place.path, path));
            });
            row.append(show);
          }
        }
        return row;
      }),
    );
    if (!rows.length) {
      ui.list.replaceChildren(el("p", "compare-empty", "Nothing to show with these filters."));
    }
    const left = rows.length - task.shown;
    ui.more.classList.toggle("hidden", left <= 0);
    ui.more.textContent = `Show more (${left.toLocaleString()} left)`;
  }

  function renderChips() {
    ui.chips.replaceChildren(
      ...Object.entries(KINDS).map(([kind, label]) => {
        const chip = el("button", "compare-chip");
        chip.dataset.kind = kind;
        chip.disabled = !task.counts[kind];
        chip.setAttribute("aria-pressed", String(task.filters.has(kind)));
        chip.append(el("span", "compare-dot"), label, el("strong", "", task.counts[kind].toLocaleString()));
        chip.addEventListener("click", () => {
          if (!task.filters.delete(kind)) {
            task.filters.add(kind);
          }
          task.shown = PAGE;
          renderChips();
          renderRows();
        });
        return chip;
      }),
    );
  }

  function renderFixes() {
    const { lists, oneWay, cancelled } = task;
    const fixes = [
      { files: lists.left, label: "missing file", from: "left", to: "right", overwrite: false },
      { files: oneWay ? [] : lists.right, label: "missing file", from: "right", to: "left", overwrite: false },
      { files: lists.different, label: "different file", from: "left", to: "right", overwrite: true },
    ];
    const useful = cancelled ? [] : fixes.filter((fix) => fix.files.length);
    ui.fixes.classList.toggle("hidden", !useful.length);
    ui.fixes.replaceChildren(
      ...useful.map(({ files, label, from, to, overwrite }) => {
        const button = el("button", "btn btn-ghost", `Copy ${plural(files.length, label)} to the ${to}`);
        button.addEventListener("click", () => {
          task.onCopy({
            task,
            files: [...files],
            label: plural(files.length, label),
            source: task[from],
            destination: task[to],
            overwrite,
            done: close,
          });
        });
        return button;
      }),
    );
  }

  function renderVerdict() {
    const failed = task.phase === "failed";
    const matches = task.phase === "done" && total(task.counts) === task.counts.same && !task.cancelled;
    ui.verdict.classList.toggle("hidden", !failed && !matches);
    ui.verdict.classList.toggle("is-error", failed);
    ui.verdictIcon.replaceChildren(icon(failed ? "i-alert" : "i-check"));
    ui.verdictTitle.textContent = failed ? "Couldn't compare these folders" : "Both folders match";
    ui.verdictText.textContent = failed
      ? task.message
      : task.counts.same
        ? `${plural(task.counts.same, "file")} checked.`
        : "There are no files on either side.";
    return !failed && !matches;
  }

  function render() {
    if (!visible) {
      return;
    }
    const { phase } = task;
    ui.card.dataset.phase = phase;
    ui.start.textContent = { setup: "Compare", failed: "Try again", done: "Compare again" }[phase] || "";
    ui.start.classList.toggle("hidden", phase === "running");
    ui.stop.classList.toggle("hidden", phase !== "running");
    ui.options.classList.toggle("hidden", phase === "running" || phase === "setup");
    ui.close.textContent = phase === "running" ? "Run in background" : "Close";
    if (phase === "setup") {
      ui.subtitle.textContent = "See what's missing or different between two folders.";
      ui.left.textContent = pathOf(task.left);
      ui.left.title = ui.left.textContent;
      ui.right.textContent = pathOf(task.right);
      ui.right.title = ui.right.textContent;
      ui.method.value = task.method;
      ui.oneWay.checked = task.oneWay;
      ui.vaultNote.classList.toggle("hidden", !usesVault());
      return;
    }
    if (phase === "running") {
      ui.subtitle.textContent = `${pathOf(task.left)} and ${pathOf(task.right)}`;
      const found = total(task.counts) === task.counts.same ? "" : ` · ${summary(task.counts)}`;
      ui.progress.textContent = `${plural(total(task.counts), "file")} checked in ${elapsed()}${found}`;
      return;
    }
    ui.subtitle.textContent =
      phase === "failed"
        ? `${pathOf(task.left)} and ${pathOf(task.right)}`
        : `${plural(total(task.counts), "file")} checked in ${elapsed()}${task.cancelled ? ", stopped early" : ""}`;
    const notes = [];
    if (phase === "done" && task.sizeOnly && task.method === "checksum") {
      notes.push("These remotes don't share a checksum, so file sizes were compared.");
    }
    if (phase === "done" && task.message) {
      notes.push(task.message);
    }
    ui.note.textContent = notes.join(" ");
    const list = renderVerdict();
    for (const part of [ui.chips, ui.list]) {
      part.classList.toggle("hidden", !list);
    }
    ui.more.classList.add("hidden");
    ui.fixes.classList.add("hidden");
    if (list) {
      renderChips();
      renderRows();
      renderFixes();
    }
  }

  async function start() {
    const current = task;
    if (current.phase === "setup") {
      current.method = ui.method.value;
      current.oneWay = ui.oneWay.checked;
    }
    reset();
    Object.assign(current, { id: nextId("compare"), phase: "running", startedAt: Date.now() });
    tasks.add(current);
    render();
    ui.stop.focus();
    const timer = setInterval(() => {
      if (task === current) {
        render();
      }
    }, 1000);
    try {
      const { left, right, method, oneWay } = current;
      const result = await bridge().compareFolders({
        id: current.id,
        left: { remote: left.remote, path: left.path },
        right: { remote: right.remote, path: right.path },
        method,
        oneWay,
      });
      Object.assign(current, { ...result, message: result.warning, phase: "done" });
    } catch (error) {
      Object.assign(current, { message: error.message, phase: "failed" });
    }
    clearInterval(timer);
    current.finishedAt = Date.now();
    if (visible && task === current) {
      render();
      return;
    }
    setTimeout(() => tasks.delete(current), 5000);
    if (!current.cancelled) {
      window.Toast.show({
        key: current.id,
        title: current.phase === "failed" ? "Couldn't compare the folders" : "Compare finished",
        text: current.phase === "failed" ? current.message : summary(current.counts),
        tone: current.phase === "failed" ? "error" : "success",
        duration: 12000,
        action: { label: "Show results", run: () => show(current) },
      });
    }
  }

  function show(next) {
    task = next;
    visible = true;
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    render();
    (task.phase === "running" ? ui.stop : ui.start).focus();
  }

  function open(request) {
    const { left, right } = request;
    const same = (candidate) => pathOf(candidate.left) === pathOf(left) && pathOf(candidate.right) === pathOf(right);
    const running = [...tasks].find((candidate) => candidate.phase === "running" && same(candidate));
    if (running) {
      show(running);
      return;
    }
    task = { method: "checksum", oneWay: false, ...request, phase: "setup" };
    reset();
    show(task);
    if (request.autoStart) {
      void start();
    }
  }

  function close() {
    if (!visible) {
      return;
    }
    visible = false;
    if (task.phase === "running") {
      window.Toast.show({
        key: task.id,
        title: "Still comparing",
        text: "You'll get a message when it's done.",
        tone: "running",
        action: { label: "Show", run: ((current) => () => show(current))(task) },
      });
    } else {
      tasks.delete(task);
    }
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
  }

  bridge()?.onCompareProgress(({ id, items, counts }) => {
    const current = [...tasks].find((candidate) => candidate.id === id);
    if (!current) {
      return;
    }
    for (const [kind, path] of items) {
      current.lists[kind].push(path);
    }
    current.counts = counts;
    if (task === current) {
      render();
    }
  });
  ui.start.addEventListener("click", () => void start());
  ui.stop.addEventListener("click", () => {
    bridge()
      .cancelScan(task.id)
      .catch(() => {});
  });
  ui.close.addEventListener("click", close);
  $("compare-backdrop").addEventListener("click", close);
  ui.options.addEventListener("click", () => {
    task.phase = "setup";
    render();
  });
  $("compare-swap").addEventListener("click", () => {
    [task.left, task.right] = [task.right, task.left];
    task.method = ui.method.value;
    task.oneWay = ui.oneWay.checked;
    render();
  });
  ui.more.addEventListener("click", () => {
    task.shown += PAGE;
    renderRows();
  });
  ui.dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      close();
    }
  });

  window.FolderCompare = { open };
})();
