(() => {
  const ui = {
    view: document.getElementById("history-view"),
    tab: document.querySelector('.nav-item[data-view="history"]'),
    filter: document.getElementById("run-history-filter"),
    job: document.getElementById("run-history-job"),
    summary: document.getElementById("run-history-summary"),
    list: document.getElementById("run-history-list"),
    empty: document.getElementById("run-history-empty"),
    clearBtn: document.getElementById("run-history-clear"),
    detail: document.getElementById("run-detail-dialog"),
    detailTitle: document.getElementById("run-detail-title"),
    detailTags: document.getElementById("run-detail-tags"),
    detailBody: document.getElementById("run-detail-body"),
    detailNewer: document.getElementById("run-detail-newer"),
    detailOlder: document.getElementById("run-detail-older"),
    detailX: document.getElementById("run-detail-x"),
    detailCopyLog: document.getElementById("run-detail-copy-log"),
    detailLoad: document.getElementById("run-detail-load"),
    detailDelete: document.getElementById("run-detail-delete"),
    detailClose: document.getElementById("run-detail-close"),
  };

  const STATUS_LABELS = { success: "Done", failed: "Failed", cancelled: "Cancelled" };
  const STATUS_BADGES = { success: "success", failed: "error", cancelled: "cancelled" };
  const OPERATION_LABELS = { copy: "Copy", sync: "Sync", move: "Move", bisync: "Bisync" };
  const ARM_MS = 4000;
  const MAX_STAGGER_INDEX = 14;
  const ERROR_LINE = /\b(ERROR|CRITICAL|FATAL)\b|\bfailed\b/i;
  const SIZE_UNITS = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
  const IS_WINDOWS = navigator.userAgent.includes("Windows");
  const PLAIN_ARG = IS_WINDOWS ? /^[\w@%+=:,./\\-]+$/ : /^[\w@%+=:,./-]+$/;

  let runs = [];
  let loadError = "";
  let options = {};
  let clearArmedTimer = null;
  let deleteArmedTimer = null;
  let detailRunId = null;
  let detailLog = "";
  let detailToken = 0;

  function sameDay(a, b) {
    return a.toDateString() === b.toDateString();
  }

  function dayWord(date) {
    const today = new Date();
    const yesterday = new Date();
    yesterday.setDate(today.getDate() - 1);
    if (sameDay(date, today)) {
      return "Today";
    }
    if (sameDay(date, yesterday)) {
      return "Yesterday";
    }
    return "";
  }

  function formatTime(timestamp) {
    return new Date(timestamp).toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  }

  function formatWhen(timestamp) {
    const date = new Date(timestamp);
    const word = dayWord(date);
    if (word) {
      return `${word.toLowerCase()} ${formatTime(timestamp)}`;
    }
    const sameYear = date.getFullYear() === new Date().getFullYear();
    return `${date.toLocaleDateString(undefined, { day: "numeric", month: "short", ...(sameYear ? {} : { year: "numeric" }) })} ${formatTime(timestamp)}`;
  }

  function formatDay(timestamp) {
    const date = new Date(timestamp);
    const word = dayWord(date);
    if (word) {
      return word;
    }
    const sameYear = date.getFullYear() === new Date().getFullYear();
    return date.toLocaleDateString(undefined, {
      weekday: "long",
      day: "numeric",
      month: "short",
      ...(sameYear ? {} : { year: "numeric" }),
    });
  }

  function formatDuration(ms) {
    const seconds = Math.max(0, Math.round(ms / 1000));
    if (seconds < 60) {
      return `${seconds}s`;
    }
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) {
      return `${minutes}m ${seconds % 60}s`;
    }
    const hours = Math.floor(minutes / 60);
    return `${hours}h ${minutes % 60}m`;
  }

  function formatSize(bytes) {
    let value = Math.max(0, bytes);
    let unit = 0;
    while (value >= 1024 && unit < SIZE_UNITS.length - 1) {
      value /= 1024;
      unit += 1;
    }
    const digits = unit === 0 || value >= 100 ? 0 : value >= 10 ? 1 : 2;
    return `${value.toFixed(digits)} ${SIZE_UNITS[unit]}`;
  }

  function averageSpeed(run) {
    const bytes = window.SpeedGraph?.parseRate?.(run.transferred || "");
    const seconds = (run.finishedAt - run.startedAt) / 1000;
    if (!bytes || seconds < 1) {
      return "—";
    }
    return `${formatSize(bytes / seconds)}/s`;
  }

  function plural(count, word) {
    return `${count.toLocaleString()} ${word}${count === 1 ? "" : "s"}`;
  }

  function cleanError(error) {
    return String(error?.message || error || "");
  }

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    if (text !== undefined) {
      node.textContent = text;
    }
    return node;
  }

  function icon(name) {
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("class", "icon icon-sm");
    const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
    use.setAttribute("href", `#${name}`);
    svg.append(use);
    return svg;
  }

  function hasTransferred(run) {
    return run.transferred && !/^0(\.0+)?\s*B?$/i.test(run.transferred);
  }

  function runDetails(run) {
    const details = [];
    if (hasTransferred(run)) {
      details.push({
        kind: "size",
        text: run.total && run.total !== run.transferred ? `${run.transferred} of ${run.total}` : run.transferred,
      });
    }
    if (run.files) {
      details.push({ kind: "files", text: plural(run.files, "file") });
    }
    if (run.errors) {
      details.push({ kind: "errors", text: plural(run.errors, "error") });
    }
    if (run.dryRun) {
      details.push({ kind: "dry-run", text: "Dry run" });
    }
    return details.length ? details : [{ kind: "empty", text: "Nothing transferred" }];
  }

  function jobKey(run) {
    return run.jobId ? `job:${run.jobId}` : `run:${run.operation}|${run.source}|${run.destination}`;
  }

  function jobLabel(run) {
    const operation = OPERATION_LABELS[run.operation] || run.operation;
    return run.name || `${operation}: ${run.source} → ${run.destination}`;
  }

  function renderJobOptions() {
    const selected = ui.job.value;
    const jobs = new Map();
    for (const run of runs) {
      const key = jobKey(run);
      const job = jobs.get(key);
      if (job) {
        job.count += 1;
      } else {
        jobs.set(key, { label: jobLabel(run), count: 1 });
      }
    }
    const allOption = el("option", "", "All jobs");
    allOption.value = "";
    ui.job.replaceChildren(
      allOption,
      ...[...jobs].map(([key, job]) => {
        const option = el("option", "", `${job.label} (${job.count})`);
        option.value = key;
        option.title = job.label;
        return option;
      }),
    );
    ui.job.value = jobs.has(selected) ? selected : "";
  }

  function jobRuns() {
    return ui.job.value ? runs.filter((run) => jobKey(run) === ui.job.value) : runs;
  }

  function filteredRuns() {
    const scoped = jobRuns();
    switch (ui.filter.value) {
      case "failed":
        return scoped.filter((run) => run.status === "failed");
      case "cancelled":
        return scoped.filter((run) => run.status === "cancelled");
      case "dry-run":
        return scoped.filter((run) => run.dryRun);
      default:
        return scoped;
    }
  }

  function renderSummary() {
    const scoped = jobRuns();
    if (!scoped.length) {
      ui.summary.textContent = "";
      return;
    }
    const failed = scoped.filter((run) => run.status === "failed").length;
    const lastSuccess = scoped.find((run) => run.status === "success");
    const parts = [plural(scoped.length, "run")];
    if (failed) {
      parts.push(`${failed} failed`);
    }
    if (lastSuccess) {
      parts.push(`last success ${formatWhen(lastSuccess.finishedAt)}`);
    }
    ui.summary.textContent = parts.join(" · ");
  }

  function renderRun(run, index) {
    const item = el("li", `run-history-item is-${run.status}`);
    item.style.setProperty("--i", String(Math.min(index, MAX_STAGGER_INDEX)));
    item.append(el("span", "run-history-dot"));

    const body = el("div", "run-history-body");
    body.tabIndex = 0;
    body.setAttribute("role", "button");
    body.setAttribute("aria-haspopup", "dialog");
    body.dataset.runId = run.id;
    body.setAttribute("aria-label", `Show details for ${jobLabel(run)}`);

    const row = el("div", "run-history-row");
    const main = el("div", "run-history-main");
    const operation = OPERATION_LABELS[run.operation] || run.operation;
    const heading = el("p", "run-history-name");
    heading.append(
      el("span", "run-history-title", run.name || `${operation} job`),
      el("span", `run-history-op op-${run.operation}`, operation),
    );
    const paths = el("p", "run-history-paths", `${run.source} → ${run.destination}`);
    paths.title = paths.textContent;
    main.append(heading, paths);

    const when = el("div", "run-history-when");
    const time = el("time", "", formatTime(run.startedAt));
    time.dateTime = new Date(run.startedAt).toISOString();
    time.title = new Date(run.startedAt).toLocaleString();
    when.append(time, el("span", "run-history-duration", formatDuration(run.finishedAt - run.startedAt)));
    row.append(main, when);

    const foot = el("div", "run-history-foot");
    const detail = el("p", "run-history-detail");
    detail.append(
      el("span", `job-badge ${STATUS_BADGES[run.status] || ""}`, STATUS_LABELS[run.status] || run.status),
      ...runDetails(run).map(({ kind, text }) => el("span", `run-history-chip is-${kind}`, text)),
    );
    const actions = el("div", "run-history-item-actions");
    const loadBtn = el("button", "btn btn-ghost run-history-load", "Load job");
    loadBtn.type = "button";
    loadBtn.dataset.action = "load";
    loadBtn.disabled = !canLoad();
    actions.append(loadBtn);
    foot.append(detail, actions);
    body.append(row, foot);

    if (run.status === "failed" && run.message) {
      body.append(el("p", "run-history-message", run.message));
    }

    item.append(body);
    return item;
  }

  function renderRunList(visible) {
    const nodes = [];
    let lastDay = "";
    visible.forEach((run, index) => {
      const day = formatDay(run.startedAt);
      if (day !== lastDay) {
        lastDay = day;
        const header = el("li", "run-history-day", day);
        header.style.setProperty("--i", String(Math.min(index, MAX_STAGGER_INDEX)));
        nodes.push(header);
      }
      nodes.push(renderRun(run, index));
    });
    return nodes;
  }

  function canLoad() {
    return options.canLoad ? options.canLoad() : true;
  }

  function loadRun(run) {
    if (canLoad()) {
      options.onLoad?.(run);
    }
  }

  function doubleEndSlashes(text) {
    let end = text.length;
    while (end > 0 && text[end - 1] === "\\") {
      end -= 1;
    }
    return text + text.slice(end);
  }

  function quoteArg(value) {
    if (PLAIN_ARG.test(value)) {
      return value;
    }
    if (!IS_WINDOWS) {
      return `'${value.split("'").join("'\\''")}'`;
    }
    return `"${value.split('"').map(doubleEndSlashes).join('\\"')}"`;
  }

  function joinLines(text) {
    return text
      .split(/[\r\n]/)
      .map((line) => line.trim())
      .filter(Boolean)
      .join(" ");
  }

  function rebuildCommand(run) {
    const parts = ["rclone", run.operation, quoteArg(run.source), quoteArg(run.destination)];
    if (run.dryRun) {
      parts.push("--dry-run");
    }
    if (run.deleteExcluded) {
      parts.push("--delete-excluded");
    }
    if (run.extraArgs) {
      parts.push(joinLines(run.extraArgs));
    }
    return parts.join(" ");
  }

  function flashLabel(button, text) {
    const label = button.querySelector("span") || button;
    const original = label.dataset.label || label.textContent;
    label.dataset.label = original;
    label.textContent = text;
    setTimeout(() => {
      label.textContent = original;
    }, 1600);
  }

  function copyButton(getText) {
    const button = el("button", "btn btn-ghost run-detail-copy", "Copy");
    button.type = "button";
    button.addEventListener("click", async () => {
      try {
        await navigator.clipboard.writeText(getText());
        flashLabel(button, "Copied");
      } catch {
        flashLabel(button, "Copy failed");
      }
    });
    return button;
  }

  function detailStat(label, value, tone) {
    const card = el("div", tone ? `run-detail-stat is-${tone}` : "run-detail-stat");
    card.append(el("span", "run-detail-stat-label", label), el("span", "run-detail-stat-value", value));
    return card;
  }

  function detailField(label, value, { copy = false, wide = false, mono = true } = {}) {
    const field = el("div", `run-detail-field${wide ? " is-wide" : ""}`);
    field.append(el("span", "run-detail-label", label));
    const line = el("div", "run-detail-value-row");
    line.append(el("span", `run-detail-value${mono ? " is-mono" : ""}`, value));
    if (copy) {
      line.append(copyButton(() => value));
    }
    field.append(line);
    return field;
  }

  function detailFlags(run) {
    const flags = [];
    if (run.dryRun) {
      flags.push("Dry run");
    }
    if (run.deleteExcluded) {
      flags.push("Delete excluded");
    }
    return flags.length ? flags.join(", ") : "None";
  }

  function renderLogLines(box, text) {
    const lines = text.trimEnd().split(/\r?\n/);
    box.replaceChildren(
      ...lines.map((line) => el("span", ERROR_LINE.test(line) ? "run-detail-log-line is-error" : "run-detail-log-line", line || " ")),
    );
  }

  async function loadDetailLog(run, box) {
    const token = ++detailToken;
    detailLog = "";
    ui.detailCopyLog.disabled = true;
    box.classList.add("is-empty");
    if (!run.hasLog) {
      box.textContent = run.status === "success" ? "Logs are only kept for runs that failed or were cancelled." : "No output was kept for this run.";
      return;
    }
    box.textContent = "Loading…";
    try {
      const log = await window.rcloneGui.getRunLog(run.id);
      if (token !== detailToken) {
        return;
      }
      if (!log) {
        box.textContent = "No output was kept for this run.";
        return;
      }
      detailLog = log;
      box.classList.remove("is-empty");
      renderLogLines(box, log);
      box.scrollTop = box.scrollHeight;
      ui.detailCopyLog.disabled = false;
    } catch (error) {
      if (token === detailToken) {
        box.textContent = cleanError(error);
      }
    }
  }

  function renderDetail() {
    const visible = filteredRuns();
    const index = visible.findIndex((run) => run.id === detailRunId);
    const run = visible[index] || runs.find((entry) => entry.id === detailRunId);
    if (!run) {
      closeDetail();
      return;
    }
    disarmDelete();
    const operation = OPERATION_LABELS[run.operation] || run.operation;
    const stamp = (time) => new Date(time).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

    ui.detailTitle.textContent = run.name || `${run.source} → ${run.destination}`;
    ui.detailTags.replaceChildren(
      el("span", `job-badge ${STATUS_BADGES[run.status] || ""}`, STATUS_LABELS[run.status] || run.status),
      el("span", `run-history-op op-${run.operation}`, operation),
      ...(run.dryRun ? [el("span", "run-history-chip is-dry-run", "Dry run")] : []),
    );
    ui.detailNewer.disabled = index <= 0;
    ui.detailOlder.disabled = index < 0 || index >= visible.length - 1;
    ui.detailLoad.disabled = !canLoad();

    const stats = el("div", "run-detail-stats");
    const transferred = run.total && run.total !== run.transferred ? `${run.transferred} of ${run.total}` : run.transferred || "—";
    stats.append(
      detailStat("Started", stamp(run.startedAt)),
      detailStat("Finished", stamp(run.finishedAt)),
      detailStat("Duration", formatDuration(run.finishedAt - run.startedAt)),
      detailStat("Transferred", transferred),
      detailStat("Average speed", averageSpeed(run)),
      detailStat("Files", (run.files || 0).toLocaleString()),
      detailStat("Errors", (run.errors || 0).toLocaleString(), run.errors ? "danger" : ""),
    );

    const fields = el("div", "run-detail-fields");
    fields.append(
      detailField("Operation", operation, { mono: false }),
      detailField("Flags", detailFlags(run), { mono: false }),
      detailField("Source", run.source, { copy: true, wide: true }),
      detailField("Destination", run.destination, { copy: true, wide: true }),
    );
    if (run.extraArgs) {
      fields.append(detailField("Extra args", run.extraArgs, { copy: true, wide: true }));
    }
    fields.append(detailField("Command", rebuildCommand(run), { copy: true, wide: true }));

    const nodes = [stats];
    if (run.status === "failed" && run.message) {
      nodes.push(el("p", "run-history-message run-detail-error", run.message));
    }
    const logBox = el("pre", "run-history-log run-detail-log");
    nodes.push(fields, el("p", "run-detail-label run-detail-log-head", "Log"), logBox);
    ui.detailBody.replaceChildren(...nodes);
    ui.detailBody.scrollTop = 0;
    void loadDetailLog(run, logBox);
  }

  function openDetail(runId) {
    detailRunId = runId;
    renderDetail();
    ui.detail.classList.remove("hidden");
    ui.detail.setAttribute("aria-hidden", "false");
    document.addEventListener("keydown", onDetailKeydown, true);
    ui.detailClose.focus();
  }

  function closeDetail() {
    const runId = detailRunId;
    detailRunId = null;
    detailToken += 1;
    disarmDelete();
    ui.detail.classList.add("hidden");
    ui.detail.setAttribute("aria-hidden", "true");
    document.removeEventListener("keydown", onDetailKeydown, true);
    const row = [...ui.list.querySelectorAll(".run-history-body")].find((node) => node.dataset.runId === runId);
    row?.focus({ preventScroll: true });
  }

  function stepDetail(offset) {
    const visible = filteredRuns();
    const next = visible[visible.findIndex((run) => run.id === detailRunId) + offset];
    if (next) {
      detailRunId = next.id;
      renderDetail();
    }
  }

  function onDetailKeydown(event) {
    if (event.key === "Escape") {
      event.stopPropagation();
      closeDetail();
    } else if (event.key === "ArrowLeft") {
      event.preventDefault();
      stepDetail(-1);
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      stepDetail(1);
    }
  }

  function renderTabAlert() {
    const lastFailed = runs[0]?.status === "failed";
    ui.tab?.classList.toggle("has-alert", lastFailed);
    if (ui.tab) {
      ui.tab.title = lastFailed ? `Last run failed: ${jobLabel(runs[0])}` : "";
    }
  }

  function isVisible() {
    return !ui.view.classList.contains("hidden");
  }

  function render() {
    renderTabAlert();
    if (!isVisible()) {
      return;
    }
    renderJobOptions();
    const visible = filteredRuns();
    ui.list.replaceChildren(...renderRunList(visible));
    ui.empty.textContent = loadError || (runs.length ? "No runs match this filter." : "Nothing here yet. Finished jobs show up here.");
    ui.empty.classList.toggle("hidden", visible.length > 0);
    ui.clearBtn.disabled = runs.length === 0;
    renderSummary();
    if (detailRunId) {
      renderDetail();
    }
  }

  async function refresh() {
    try {
      runs = await window.rcloneGui.listRuns();
      loadError = "";
    } catch (error) {
      runs = [];
      loadError = cleanError(error);
    }
    render();
  }

  function disarmClear() {
    clearTimeout(clearArmedTimer);
    clearArmedTimer = null;
    ui.clearBtn.querySelector("span").textContent = "Clear history";
    ui.clearBtn.classList.remove("is-armed");
  }

  async function clearHistory() {
    if (!clearArmedTimer) {
      ui.clearBtn.querySelector("span").textContent = "Click again to clear";
      ui.clearBtn.classList.add("is-armed");
      clearArmedTimer = setTimeout(disarmClear, ARM_MS);
      return;
    }
    disarmClear();
    try {
      await window.rcloneGui.clearRuns();
    } catch (error) {
      loadError = cleanError(error);
    }
    await refresh();
  }

  function disarmDelete() {
    clearTimeout(deleteArmedTimer);
    deleteArmedTimer = null;
    ui.detailDelete.querySelector("span").textContent = "Delete run";
    ui.detailDelete.classList.remove("is-armed");
  }

  async function deleteDetailRun() {
    if (!deleteArmedTimer) {
      ui.detailDelete.querySelector("span").textContent = "Click again to delete";
      ui.detailDelete.classList.add("is-armed");
      deleteArmedTimer = setTimeout(disarmDelete, ARM_MS);
      return;
    }
    const visible = filteredRuns();
    const index = visible.findIndex((run) => run.id === detailRunId);
    const neighbour = visible[index + 1] || visible[index - 1];
    const id = detailRunId;
    disarmDelete();
    try {
      await window.rcloneGui.deleteRun(id);
    } catch (error) {
      loadError = cleanError(error);
    }
    detailRunId = neighbour?.id || null;
    if (!detailRunId) {
      closeDetail();
    }
    await refresh();
  }

  function show() {
    render();
    void refresh();
  }

  function hide() {
    disarmClear();
    if (detailRunId) {
      closeDetail();
    }
  }

  function syncLoadButtons() {
    const allowed = canLoad();
    for (const button of ui.list.querySelectorAll(".run-history-load")) {
      button.disabled = !allowed;
    }
    ui.detailLoad.disabled = !allowed;
  }

  ui.list.addEventListener("click", (event) => {
    const body = event.target.closest(".run-history-body");
    if (!body) {
      return;
    }
    const run = runs.find((entry) => entry.id === body.dataset.runId);
    if (!run) {
      return;
    }
    if (event.target.closest("[data-action=load]")) {
      loadRun(run);
    } else if (!event.target.closest("button")) {
      openDetail(run.id);
    }
  });

  ui.list.addEventListener("keydown", (event) => {
    const body = event.target.closest(".run-history-body");
    if (body && event.target === body && (event.key === "Enter" || event.key === " ")) {
      event.preventDefault();
      openDetail(body.dataset.runId);
    }
  });

  ui.filter.addEventListener("change", render);
  ui.job.addEventListener("change", render);
  ui.clearBtn.addEventListener("click", () => void clearHistory());
  ui.detail.querySelector("[data-run-detail-close]").addEventListener("click", closeDetail);
  ui.detailClose.addEventListener("click", closeDetail);
  ui.detailX.addEventListener("click", closeDetail);
  ui.detailNewer.addEventListener("click", () => stepDetail(-1));
  ui.detailOlder.addEventListener("click", () => stepDetail(1));
  ui.detailDelete.addEventListener("click", () => void deleteDetailRun());
  ui.detailLoad.addEventListener("click", () => {
    const run = runs.find((entry) => entry.id === detailRunId);
    closeDetail();
    if (run) {
      loadRun(run);
    }
  });
  ui.detailCopyLog.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(detailLog);
      flashLabel(ui.detailCopyLog, "Copied");
    } catch {
      flashLabel(ui.detailCopyLog, "Copy failed");
    }
  });

  window.rcloneGui?.onHistoryChanged?.(() => void refresh());
  if (window.rcloneGui) {
    void refresh();
  }

  window.RunHistory = {
    show,
    hide,
    syncLoadButtons,
    setOptions(next) {
      options = { ...options, ...next };
    },
  };
})();
