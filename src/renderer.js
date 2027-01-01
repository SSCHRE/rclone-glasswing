window.addEventListener("contextmenu", (event) => event.preventDefault(), { capture: true });

if (!navigator.userAgent.includes("Windows")) {
  for (const id of ["source", "destination"]) {
    document.getElementById(id).placeholder = "remote:folder or /path/to/folder";
  }
}

const operationHints = {
  copy: { text: "Copy adds or updates files in the destination." },
  sync: {
    text: "Sync makes the destination match the source. Files only in the destination are deleted.",
    warning: true,
  },
  move: { text: "Move transfers files and deletes them from the source when done." },
  bisync: {
    text: "Bisync keeps both sides in step, in both directions. The first run needs a resync.",
    warning: true,
  },
};

const elements = {
  version: document.getElementById("rclone-version"),
  appVersion: document.getElementById("app-version"),
  operation: document.getElementById("operation"),
  operationButtons: [...document.querySelectorAll("#operation [data-op]")],
  operationHint: document.getElementById("operation-hint"),
  source: document.getElementById("source"),
  destination: document.getElementById("destination"),
  swapPaths: document.getElementById("swap-paths"),
  browseButtons: [...document.querySelectorAll("[data-target]")],
  remotePicker: document.getElementById("remote-picker"),
  remotePath: document.getElementById("remote-path"),
  extraFlags: document.getElementById("extra-flags"),
  dryRun: document.getElementById("dry-run"),
  deleteExcluded: document.getElementById("delete-excluded"),
  resync: document.getElementById("resync"),
  resyncRow: document.getElementById("resync-row"),
  runJob: document.getElementById("run-job"),
  stopJob: document.getElementById("stop-job"),
  refreshRemotes: document.getElementById("refresh-remotes"),
  clearLog: document.getElementById("clear-log"),
  status: document.getElementById("status"),
  pageTitle: document.getElementById("page-title"),
  pageTitleIcon: document.getElementById("page-title-icon"),
  nav: document.querySelector(".nav"),
  navIndicator: document.querySelector(".nav-indicator"),
  navItems: [...document.querySelectorAll(".nav-item[data-view]")],
  appearanceButton: document.getElementById("appearance-btn"),
  appearancePopover: document.getElementById("appearance-popover"),
  textSizeDown: document.getElementById("text-size-down"),
  textSizeUp: document.getElementById("text-size-up"),
  textSizeValue: document.getElementById("text-size-value"),
  viewPanels: [...document.querySelectorAll("[data-view-panel]")],
  soonTitle: document.getElementById("soon-title"),
  soonIcon: document.getElementById("soon-icon"),
  popupRoot: document.getElementById("popup-root"),
  popupCard: document.querySelector(".popup-card"),
  popupTitle: document.getElementById("popup-title"),
  popupMessage: document.getElementById("popup-message"),
  popupClose: document.getElementById("popup-close"),
  savedJobs: document.getElementById("saved-jobs"),
  savedJobsCount: document.getElementById("saved-jobs-count"),
  savedJobsList: document.getElementById("saved-jobs-list"),
  savedJobsEmpty: document.getElementById("saved-jobs-empty"),
  savedJobsSave: document.getElementById("saved-jobs-save"),
  savedJobName: document.getElementById("saved-job-name"),
  saveJob: document.getElementById("save-job"),
};

const outputPanel = new JobOutputPanel(document.querySelector(".output-panel"));

let activeJobId = null;
let operation = "copy";
let currentView = "jobs";
let remotes = [];
let statusHideTimeout = null;
let statusFadeTimeout = null;
let popupHideTimeout = null;
let savedJobs = [];
let pendingDeleteId = null;
let pendingDeleteTimeout = null;
let renamingId = null;

const STATUS_FADE_MS = 450;
const POPUP_AUTO_CLOSE_MS = 3500;

function hidePopup() {
  if (popupHideTimeout) {
    clearTimeout(popupHideTimeout);
    popupHideTimeout = null;
  }
  elements.popupRoot.classList.add("hidden");
  elements.popupRoot.setAttribute("aria-hidden", "true");
  elements.popupCard.classList.remove("success", "error", "info");
}

function showPopup({ title, message, type = "success", autoClose = true }) {
  hidePopup();
  elements.popupTitle.textContent = title;
  elements.popupMessage.textContent = message;
  elements.popupCard.classList.add(type);
  elements.popupRoot.classList.remove("hidden");
  elements.popupRoot.setAttribute("aria-hidden", "false");
  elements.popupClose.focus();
  if (autoClose) {
    popupHideTimeout = setTimeout(hidePopup, POPUP_AUTO_CLOSE_MS);
  }
}

function clearStatusTimeouts() {
  clearTimeout(statusHideTimeout);
  clearTimeout(statusFadeTimeout);
  statusHideTimeout = null;
  statusFadeTimeout = null;
}

function setStatus(text, tone = "", options = {}) {
  clearStatusTimeouts();
  elements.status.textContent = text;
  elements.status.className = `status ${tone}`.trim();

  if (options.hideAfter) {
    statusHideTimeout = setTimeout(() => {
      elements.status.classList.add("is-fading-out");
      statusFadeTimeout = setTimeout(() => {
        elements.status.textContent = "";
        elements.status.className = "status";
      }, STATUS_FADE_MS);
    }, options.hideAfter);
  }
}

function setOperation(next) {
  operation = next;
  const index = elements.operationButtons.findIndex((button) => button.dataset.op === next);
  elements.operation.style.setProperty("--seg-index", String(index));
  for (const button of elements.operationButtons) {
    const active = button.dataset.op === next;
    button.classList.toggle("is-active", active);
    button.setAttribute("aria-checked", String(active));
  }
  const hint = operationHints[next];
  elements.operationHint.textContent = hint.text;
  elements.operationHint.classList.toggle("is-warning", Boolean(hint.warning));
  elements.operationHint.style.animation = "none";
  void elements.operationHint.offsetWidth;
  elements.operationHint.style.animation = "";
  updateDeleteExcluded();
  elements.resyncRow.classList.toggle("hidden", next !== "bisync");
  if (next !== "bisync") {
    elements.resync.checked = false;
  }
  renderSavedJobs();
}

function updateDeleteExcluded() {
  const allowed = operation === "sync" && activeJobId === null;
  elements.deleteExcluded.disabled = !allowed;
  if (operation !== "sync") {
    elements.deleteExcluded.checked = false;
  }
}

function setRunning(isRunning) {
  elements.runJob.disabled = isRunning;
  elements.stopJob.disabled = !isRunning;
  for (const control of [
    ...elements.operationButtons,
    ...elements.browseButtons,
    elements.source,
    elements.destination,
    elements.swapPaths,
    elements.extraFlags,
    elements.dryRun,
    elements.resync,
  ]) {
    control.disabled = isRunning;
  }
  renderSavedJobs();
  window.RunHistory?.syncLoadButtons();
  if (isRunning) {
    elements.deleteExcluded.disabled = true;
  } else {
    updateDeleteExcluded();
  }
}

function trimSlashes(path) {
  let start = 0;
  let end = path.length;
  while (path[start] === "/") {
    start += 1;
  }
  while (end > start && path[end - 1] === "/") {
    end -= 1;
  }
  return path.slice(start, end);
}

function formatRemotePath(remote, subPath) {
  const trimmedPath = trimSlashes(subPath.trim());
  return trimmedPath ? `${remote}:${trimmedPath}` : `${remote}:`;
}

function parseFlags(input) {
  const args = [];
  const pattern = /"([^"]*)"|'([^']*)'|(\S+)/g;
  let current = null;
  let lastEnd = -1;
  for (const match of input.matchAll(pattern)) {
    const piece = match[1] ?? match[2] ?? match[3];
    if (current !== null && match.index === lastEnd) {
      current += piece;
    } else {
      if (current !== null) {
        args.push(current);
      }
      current = piece;
    }
    lastEnd = match.index + match[0].length;
  }
  if (current !== null) {
    args.push(current);
  }
  return args;
}

function fillRemotePicker() {
  const current = elements.remotePicker.value;
  elements.remotePicker.innerHTML = '<option value="">Select a configured remote…</option>';
  for (const remote of remotes) {
    const option = document.createElement("option");
    option.value = remote;
    option.textContent = remote;
    elements.remotePicker.appendChild(option);
  }
  if (remotes.includes(current)) {
    elements.remotePicker.value = current;
  }
}

async function loadRemotes({ showFeedback = false } = {}) {
  elements.refreshRemotes.disabled = true;
  try {
    remotes = await window.rcloneGui.listRemotes();
    fillRemotePicker();
    window.Browse?.setRemotes(remotes);
    window.SignIns?.setRemotes(remotes);
    const countLabel = `${remotes.length} remote${remotes.length === 1 ? "" : "s"}`;
    if (showFeedback) {
      showPopup({ title: "Remotes reloaded", message: `Loaded ${countLabel}.`, type: "success" });
    }
  } catch (error) {
    const message = error.message || "Could not list remotes.";
    if (showFeedback) {
      showPopup({ title: "Reload failed", message, type: "error", autoClose: false });
    } else {
      setStatus(`Could not list remotes: ${message}`, "error");
    }
  } finally {
    elements.refreshRemotes.disabled = false;
  }
}

function restartAnimation(element, className) {
  element.classList.remove(className);
  void element.offsetWidth;
  element.classList.add(className);
}

function moveNavIndicator({ animate = true } = {}) {
  const active = elements.navItems.find((item) => item.classList.contains("is-active"));
  if (!active) {
    return;
  }
  elements.nav.classList.toggle("no-anim", !animate);
  elements.navIndicator.style.height = `${active.offsetHeight}px`;
  elements.navIndicator.style.transform = `translateY(${active.offsetTop}px)`;
  if (!animate) {
    void elements.navIndicator.offsetWidth;
    elements.nav.classList.remove("no-anim");
  }
}

function showView(name) {
  const item = elements.navItems.find((navItem) => navItem.dataset.view === name);
  if (!item || name === currentView) {
    return;
  }
  currentView = name;
  for (const navItem of elements.navItems) {
    navItem.classList.toggle("is-active", navItem === item);
  }
  moveNavIndicator();

  const hasPanel = elements.viewPanels.some((panel) => panel.dataset.viewPanel === name);
  const panelName = hasPanel ? name : "soon";
  for (const panel of elements.viewPanels) {
    const visible = panel.dataset.viewPanel === panelName;
    panel.classList.toggle("hidden", !visible);
    if (visible) {
      restartAnimation(panel, "view-enter");
    }
  }

  elements.pageTitle.textContent = item.dataset.title;
  elements.pageTitleIcon.setAttribute("href", `#${item.dataset.icon}`);
  restartAnimation(elements.pageTitle.parentElement, "title-swap");
  if (!hasPanel) {
    elements.soonTitle.textContent = item.dataset.title;
    elements.soonIcon.setAttribute("href", `#${item.dataset.icon}`);
  }
  if (name === "history") {
    window.RunHistory?.show();
  } else {
    window.RunHistory?.hide();
  }
  if (name === "browse") {
    window.Browse?.show();
  } else {
    window.Browse?.hide();
  }
}

window.addEventListener("resize", () => moveNavIndicator({ animate: false }));

for (const item of elements.navItems) {
  item.addEventListener("click", () => showView(item.dataset.view));
}

document.querySelectorAll("[data-go]").forEach((button) => {
  button.addEventListener("click", () => showView(button.dataset.go));
});

document.querySelectorAll("[data-soon]").forEach((button) => {
  button.addEventListener("click", () => {
    showPopup({
      title: "Coming soon",
      message: `${button.dataset.soon} isn't available yet. It's planned for a future version of Glasswing.`,
      type: "info",
    });
  });
});

const TEXT_SIZES = [80, 90, 100, 110, 120, 130];
const TEXT_SIZE_KEY = "glasswing.textSize";
let textSize = 100;

function applyTextSize(next, { persist = true } = {}) {
  textSize = TEXT_SIZES.includes(next) ? next : 100;
  elements.textSizeValue.textContent = `${textSize}%`;
  restartAnimation(elements.textSizeValue, "is-pop");
  elements.textSizeDown.disabled = textSize === TEXT_SIZES[0];
  elements.textSizeUp.disabled = textSize === TEXT_SIZES[TEXT_SIZES.length - 1];
  window.rcloneGui?.setZoom(textSize / 100).catch(() => {});
  if (persist) {
    localStorage.setItem(TEXT_SIZE_KEY, String(textSize));
  }
}

function stepTextSize(direction) {
  const index = TEXT_SIZES.indexOf(textSize);
  const next = TEXT_SIZES[Math.max(0, Math.min(TEXT_SIZES.length - 1, index + direction))];
  if (next !== textSize) {
    applyTextSize(next);
  }
}

const THEMES = ["glass", "catppuccin"];
const THEME_KEY = "glasswing.theme";
const themeOptions = [...document.querySelectorAll("[data-theme-option]")];

function currentTheme() {
  return THEMES.includes(document.documentElement.dataset.theme) ? document.documentElement.dataset.theme : "glass";
}

function renderThemeOptions() {
  const theme = currentTheme();
  for (const option of themeOptions) {
    const checked = option.dataset.themeOption === theme;
    option.setAttribute("aria-checked", String(checked));
    option.tabIndex = checked ? 0 : -1;
  }
}

function revealTheme(swap, origin) {
  const rect = origin.getBoundingClientRect();
  const x = rect.left + 22;
  const y = rect.top + rect.height / 2;
  const radius = Math.hypot(Math.max(x, window.innerWidth - x), Math.max(y, window.innerHeight - y));
  const transition = document.startViewTransition(swap);
  transition.ready
    .then(() => {
      document.documentElement.animate(
        { clipPath: [`circle(0px at ${x}px ${y}px)`, `circle(${radius}px at ${x}px ${y}px)`] },
        { duration: 450, easing: "cubic-bezier(0.65, 0, 0.35, 1)", pseudoElement: "::view-transition-new(root)" },
      );
    })
    .catch(() => {});
}

function applyTheme(next, origin) {
  const theme = THEMES.includes(next) ? next : "glass";
  if (theme === currentTheme()) {
    return;
  }
  const swap = () => {
    document.documentElement.dataset.theme = theme;
    renderThemeOptions();
    syncWindowTheme();
  };
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (origin && document.startViewTransition && !reduced) {
    revealTheme(swap, origin);
  } else {
    swap();
  }
  try {
    localStorage.setItem(THEME_KEY, theme);
  } catch {}
}

for (const option of themeOptions) {
  option.addEventListener("click", () => applyTheme(option.dataset.themeOption, option));
  option.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") {
      return;
    }
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : -1;
    const next = themeOptions[(themeOptions.indexOf(option) + step + themeOptions.length) % themeOptions.length];
    next.focus();
    applyTheme(next.dataset.themeOption, next);
  });
}

renderThemeOptions();

const TITLEBAR_KEY = "glasswing.titlebar";
const titlebarToggle = document.getElementById("custom-titlebar");

function syncWindowTheme() {
  const dark = !titlebarToggle.checked && currentTheme() === "glass";
  window.rcloneGui?.setWindowTheme(dark ? "dark" : null).catch(() => {});
}

function showTitlebar(custom) {
  titlebarToggle.checked = custom;
  document.documentElement.classList.toggle("has-system-titlebar", !custom);
  try {
    localStorage.setItem(TITLEBAR_KEY, custom ? "custom" : "system");
  } catch {}
  syncWindowTheme();
}

titlebarToggle.addEventListener("change", async () => {
  const custom = titlebarToggle.checked;
  titlebarToggle.disabled = true;
  try {
    await window.rcloneGui.setCustomTitlebar(custom);
    showTitlebar(custom);
  } catch (error) {
    showTitlebar(!custom);
    showPopup({ title: "Couldn't change the title bar", message: error.message, type: "error" });
  }
  titlebarToggle.disabled = false;
});

window.rcloneGui
  ?.getCustomTitlebar()
  .then(showTitlebar)
  .catch(() => {});

window.usePathInJob = (target, path) => {
  const input = elements[target];
  if (input.disabled) {
    window.Toast.show({ title: "A job is still running", text: "Wait until it's done to change the form.", tone: "info" });
    return;
  }
  input.value = path;
  input.dispatchEvent(new Event("input", { bubbles: true }));
  showView("jobs");
  window.Toast.show({ title: target === "source" ? "Source set" : "Destination set", text: path });
};

function setAppearanceOpen(open) {
  elements.appearancePopover.classList.toggle("hidden", !open);
  elements.appearanceButton.setAttribute("aria-expanded", String(open));
}

elements.appearanceButton.addEventListener("click", (event) => {
  event.stopPropagation();
  setAppearanceOpen(elements.appearancePopover.classList.contains("hidden"));
});

document.addEventListener("click", (event) => {
  if (!elements.appearancePopover.contains(event.target)) {
    setAppearanceOpen(false);
  }
});

elements.textSizeDown.addEventListener("click", () => stepTextSize(-1));
elements.textSizeUp.addEventListener("click", () => stepTextSize(1));
elements.textSizeValue.addEventListener("click", () => applyTextSize(100));

document.addEventListener("keydown", (event) => {
  if (!event.ctrlKey || event.altKey || event.metaKey) {
    return;
  }
  if (event.key === "=" || event.key === "+") {
    event.preventDefault();
    stepTextSize(1);
  } else if (event.key === "-") {
    event.preventDefault();
    stepTextSize(-1);
  } else if (event.key === "0") {
    event.preventDefault();
    applyTextSize(100);
  }
});

document.getElementById("win-min").addEventListener("click", () => window.rcloneGui.minimizeWindow());
document.getElementById("win-max").addEventListener("click", () => window.rcloneGui.toggleMaximizeWindow());
document.getElementById("win-close").addEventListener("click", () => window.rcloneGui.closeWindow());

for (const button of elements.operationButtons) {
  button.addEventListener("click", () => setOperation(button.dataset.op));
}

elements.operation.addEventListener("keydown", (event) => {
  const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[event.key];
  if (!step) {
    return;
  }
  event.preventDefault();
  const ops = elements.operationButtons.map((button) => button.dataset.op);
  const next = ops[(ops.indexOf(operation) + step + ops.length) % ops.length];
  setOperation(next);
  elements.operationButtons[ops.indexOf(next)].focus();
});

for (const button of elements.browseButtons) {
  button.addEventListener("click", async () => {
    const folder = await window.rcloneGui.pickFolder();
    if (folder) {
      document.getElementById(button.dataset.target).value = folder;
      window.JobMeters.update();
    }
  });
}

elements.swapPaths.addEventListener("click", () => {
  [elements.source.value, elements.destination.value] = [elements.destination.value, elements.source.value];
  window.JobMeters.update();
});

function insertRemote(target) {
  const remote = elements.remotePicker.value;
  if (!remote) {
    setStatus("Pick a remote first.", "error", { hideAfter: 4000 });
    return;
  }
  target.value = formatRemotePath(remote, elements.remotePath.value);
  window.JobMeters.update();
}

document.getElementById("insert-remote-source").addEventListener("click", () => insertRemote(elements.source));
document.getElementById("insert-remote-dest").addEventListener("click", () => insertRemote(elements.destination));

elements.refreshRemotes.addEventListener("click", () => loadRemotes({ showFeedback: true }));

function openRemoteManager(name = null) {
  window.RemoteManager?.open({
    name,
    onChanged: () => loadRemotes(),
    onBrowse: (name) => {
      window.Browse?.openRemote(name);
      showView("browse");
    },
  });
}

document.getElementById("manage-remotes").addEventListener("click", () => openRemoteManager());
elements.popupClose.addEventListener("click", hidePopup);
elements.popupRoot.querySelector("[data-popup-close]").addEventListener("click", hidePopup);

document.addEventListener("keydown", (event) => {
  if (event.key !== "Escape") {
    return;
  }
  if (!elements.popupRoot.classList.contains("hidden")) {
    hidePopup();
  } else if (!elements.appearancePopover.classList.contains("hidden")) {
    setAppearanceOpen(false);
    elements.appearanceButton.focus();
  }
});

elements.clearLog.addEventListener("click", () => outputPanel.clear());

const OPERATION_LABELS = { copy: "Copy", sync: "Sync", move: "Move", bisync: "Bisync" };
const relativeTime = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });

function currentJobSettings() {
  return {
    operation,
    source: elements.source.value.trim(),
    destination: elements.destination.value.trim(),
    dryRun: elements.dryRun.checked,
    deleteExcluded: operation === "sync" && elements.deleteExcluded.checked,
    extraArgs: elements.extraFlags.value.trim(),
  };
}

function jobSignature(job) {
  return [
    job.operation,
    job.source.trim(),
    job.destination.trim(),
    String(Boolean(job.dryRun)),
    String(Boolean(job.deleteExcluded)),
    (job.extraArgs || "").trim(),
  ].join("\0");
}

function formatRelative(timestamp) {
  const seconds = Math.round((timestamp - Date.now()) / 1000);
  const units = [
    ["year", 31536000],
    ["month", 2592000],
    ["week", 604800],
    ["day", 86400],
    ["hour", 3600],
    ["minute", 60],
  ];
  for (const [unit, size] of units) {
    if (Math.abs(seconds) >= size) {
      return relativeTime.format(Math.round(seconds / size), unit);
    }
  }
  return "just now";
}

function scheduleLabel(job) {
  const schedule = job.schedule;
  if (!schedule?.enabled) {
    return "";
  }
  const next = schedule.nextRunAt ? `, next ${window.JobSchedule?.formatNextRun(schedule.nextRunAt) || ""}` : "";
  return `${schedule.description}${next}`;
}

function savedJobMeta(job) {
  const parts = [];
  const schedule = scheduleLabel(job);
  if (schedule) {
    parts.push({ text: schedule, tone: "scheduled" });
  }
  if (job.lastRunAt && job.runCount > 0) {
    parts.push({ text: `Ran ${formatRelative(job.lastRunAt)}` });
    if (job.lastRunSuccess === true) {
      parts.push({ text: "succeeded", tone: "success" });
    } else if (job.lastRunSuccess === false) {
      parts.push({ text: "failed", tone: "error" });
    }
    parts.push({ text: job.runCount === 1 ? "1 run" : `${job.runCount} runs` });
  } else {
    parts.push({ text: "Never run" });
  }
  if (job.dryRun) {
    parts.push({ text: "dry run" });
  }
  if (job.deleteExcluded) {
    parts.push({ text: "delete excluded" });
  }
  if (job.extraArgs) {
    parts.push({ text: job.extraArgs, mono: true });
  }
  return parts;
}

function iconButton(icon, label, action) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "saved-job-action";
  button.dataset.action = action;
  button.title = label;
  button.setAttribute("aria-label", label);
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.classList.add("icon", "icon-sm");
  const use = document.createElementNS("http://www.w3.org/2000/svg", "use");
  use.setAttribute("href", `#${icon}`);
  svg.append(use);
  button.append(svg);
  return button;
}

function savedJobItem(job, currentSignature, running) {
  const item = document.createElement("li");
  item.className = "saved-job";
  item.dataset.id = job.id;
  const isCurrent = job.signature === currentSignature;
  item.classList.toggle("is-current", isCurrent);

  const main = document.createElement(renamingId === job.id ? "div" : "button");
  main.className = "saved-job-main";
  if (main instanceof HTMLButtonElement) {
    main.type = "button";
    main.dataset.action = "load";
    main.disabled = running;
    main.title = "Load into the form";
  }

  const badge = document.createElement("span");
  badge.className = `saved-job-op op-${job.operation}`;
  badge.textContent = OPERATION_LABELS[job.operation] || job.operation;

  const text = document.createElement("span");
  text.className = "saved-job-text";

  if (renamingId === job.id) {
    const input = document.createElement("input");
    input.type = "text";
    input.className = "saved-job-rename";
    input.value = job.name;
    input.maxLength = 80;
    input.setAttribute("aria-label", "Job name");
    input.dataset.renameFor = job.id;
    text.append(input);
  } else {
    const name = document.createElement("span");
    name.className = "saved-job-name";
    name.textContent = job.name;
    text.append(name);
  }

  const route = document.createElement("span");
  route.className = "saved-job-route";
  route.textContent = `${job.source}  →  ${job.destination}`;
  route.title = `${job.source} → ${job.destination}`;

  const meta = document.createElement("span");
  meta.className = "saved-job-meta";
  for (const part of savedJobMeta(job)) {
    const span = document.createElement("span");
    span.textContent = part.text;
    if (part.tone) {
      span.className = `is-${part.tone}`;
    }
    if (part.mono) {
      span.classList.add("is-mono");
    }
    meta.append(span);
  }

  text.append(route, meta);
  main.append(badge, text);

  const actions = document.createElement("div");
  actions.className = "saved-job-actions";
  const update = iconButton("i-upload", isCurrent ? "Already matches the form" : "Update with the current form", "update");
  update.disabled = isCurrent || running;
  const scheduled = Boolean(job.schedule?.enabled);
  const schedule = iconButton("i-calendar", scheduled ? "Change the schedule" : "Schedule", "schedule");
  schedule.classList.toggle("is-scheduled", scheduled);
  const rename = iconButton("i-pencil", "Rename", "rename");
  const remove = iconButton("i-trash", pendingDeleteId === job.id ? "Click again to delete" : "Delete", "delete");
  remove.classList.add("is-danger");
  if (pendingDeleteId === job.id) {
    remove.classList.add("is-armed");
    const label = document.createElement("span");
    label.textContent = "Delete?";
    remove.append(label);
  }
  actions.append(schedule, update, rename, remove);

  item.append(main, actions);
  return item;
}

function renderSavedJobs() {
  const running = activeJobId !== null;
  const currentSignature = jobSignature(currentJobSettings());
  elements.savedJobsCount.textContent = String(savedJobs.length);
  elements.savedJobsEmpty.hidden = savedJobs.length > 0;
  elements.savedJobsList.replaceChildren(
    ...savedJobs.map((job) => savedJobItem(job, currentSignature, running)),
  );
  updateSaveButton(currentSignature);

  const renameInput = elements.savedJobsList.querySelector("[data-rename-for]");
  if (renameInput && document.activeElement !== renameInput) {
    renameInput.focus();
    renameInput.select();
  }
}

function updateSaveButton(currentSignature = jobSignature(currentJobSettings())) {
  const matching = savedJobs.find((job) => job.signature === currentSignature);
  const typedName = elements.savedJobName.value.trim();
  const label = !matching ? "Save current" : typedName ? "Rename" : "Saved";
  elements.saveJob.querySelector("span").textContent = label;
  elements.saveJob.disabled = Boolean(matching) && !typedName;
  elements.saveJob.title = matching && !typedName ? `Already saved as “${matching.name}”. Type a name to rename it.` : "";
}

async function loadSavedJobs() {
  try {
    savedJobs = await window.rcloneGui.listSavedJobs();
  } catch (error) {
    savedJobs = [];
    setStatus(error.message, "error", { hideAfter: 6000 });
  }
  renderSavedJobs();
}

function applySavedJob(job) {
  applyJobToForm(job);
  elements.savedJobs.open = false;
  renderSavedJobs();
  setStatus(`Loaded “${job.name}”.`, "success", { hideAfter: 3000 });
}

function applyJobToForm(job) {
  setOperation(job.operation);
  elements.source.value = job.source;
  elements.destination.value = job.destination;
  elements.dryRun.checked = job.dryRun;
  elements.deleteExcluded.checked = job.operation === "sync" && job.deleteExcluded;
  elements.extraFlags.value = job.extraArgs || "";
  if (job.extraArgs) {
    elements.extraFlags.closest("details").open = true;
  }
  window.JobMeters.update();
}

function disarmDelete() {
  clearTimeout(pendingDeleteTimeout);
  pendingDeleteTimeout = null;
  pendingDeleteId = null;
}

async function runSavedJobsChange(action, success) {
  try {
    savedJobs = await action();
    renderSavedJobs();
    if (success) {
      setStatus(success, "success", { hideAfter: 3000 });
    }
    return true;
  } catch (error) {
    setStatus(error.message, "error", { hideAfter: 6000 });
    return false;
  }
}

async function commitRename(input) {
  const id = input.dataset.renameFor;
  const job = savedJobs.find((entry) => entry.id === id);
  const name = input.value.trim();
  renamingId = null;
  if (!job || !name || name === job.name) {
    renderSavedJobs();
    return;
  }
  await runSavedJobsChange(() => window.rcloneGui.renameSavedJob(id, name), `Renamed to “${name}”.`);
}

elements.savedJobsList.addEventListener("click", async (event) => {
  const button = event.target.closest("[data-action]");
  const item = event.target.closest(".saved-job");
  if (!button || !item || button.disabled) {
    return;
  }
  const job = savedJobs.find((entry) => entry.id === item.dataset.id);
  if (!job) {
    return;
  }
  const { action } = button.dataset;

  if (action !== "delete") {
    disarmDelete();
  }

  if (action === "load") {
    applySavedJob(job);
  } else if (action === "update") {
    const settings = currentJobSettings();
    if (!settings.source || !settings.destination) {
      setStatus("Fill in a source and destination first.", "error", { hideAfter: 4000 });
      return;
    }
    await runSavedJobsChange(() => window.rcloneGui.updateSavedJob(job.id, settings), `Updated “${job.name}”.`);
  } else if (action === "schedule") {
    window.JobSchedule?.open(job, {
      onSaved: (saved, jobs) => {
        savedJobs = jobs;
        renderSavedJobs();
        const text = saved?.schedule?.enabled ? `“${job.name}” runs ${scheduleLabel(saved).replace(/^./, (first) => first.toLowerCase())}.` : `“${job.name}” only runs when you start it.`;
        window.Toast.show({ title: saved?.schedule?.enabled ? "Schedule saved" : "Schedule off", text, tone: "success", duration: 5000 });
      },
    });
  } else if (action === "rename") {
    renamingId = renamingId === job.id ? null : job.id;
    renderSavedJobs();
  } else if (action === "delete") {
    if (pendingDeleteId !== job.id) {
      disarmDelete();
      pendingDeleteId = job.id;
      pendingDeleteTimeout = setTimeout(() => {
        disarmDelete();
        renderSavedJobs();
      }, 3500);
      renderSavedJobs();
      return;
    }
    disarmDelete();
    await runSavedJobsChange(() => window.rcloneGui.deleteSavedJob(job.id), `Deleted “${job.name}”.`);
  }
});

elements.savedJobsList.addEventListener("keydown", (event) => {
  const input = event.target.closest("[data-rename-for]");
  if (!input) {
    return;
  }
  if (event.key === "Enter") {
    event.preventDefault();
    void commitRename(input);
  } else if (event.key === "Escape") {
    event.stopPropagation();
    renamingId = null;
    renderSavedJobs();
  }
});

elements.savedJobsList.addEventListener("focusout", (event) => {
  const input = event.target.closest("[data-rename-for]");
  if (input && renamingId === input.dataset.renameFor) {
    void commitRename(input);
  }
});

elements.savedJobsSave.addEventListener("submit", async (event) => {
  event.preventDefault();
  disarmDelete();
  const settings = currentJobSettings();
  if (!settings.source || !settings.destination) {
    setStatus("Fill in a source and destination first.", "error", { hideAfter: 4000 });
    return;
  }
  const name = elements.savedJobName.value.trim();
  const existing = savedJobs.find((job) => job.signature === jobSignature(settings));
  if (existing && !name) {
    setStatus(`Already saved as “${existing.name}”.`, "running", { hideAfter: 3500 });
    return;
  }
  const saved = await runSavedJobsChange(
    () => window.rcloneGui.saveJob(settings, name),
    existing ? `Renamed to “${name}”.` : "Job saved.",
  );
  if (saved) {
    elements.savedJobName.value = "";
  }
});

for (const control of [elements.source, elements.destination, elements.extraFlags, elements.dryRun, elements.deleteExcluded]) {
  control.addEventListener("input", () => renderSavedJobs());
  control.addEventListener("change", () => renderSavedJobs());
}

elements.savedJobName.addEventListener("input", () => updateSaveButton());

window.RunHistory?.setOptions({
  canLoad: () => activeJobId === null,
  onLoad: (run) => {
    applyJobToForm(run);
    renderSavedJobs();
    showView("jobs");
    const label = run.name || `${OPERATION_LABELS[run.operation] || run.operation} job`;
    setStatus(`Loaded “${label}” from history.`, "success", { hideAfter: 3000 });
  },
});

window.rcloneGui?.onSavedJobsChanged(() => loadSavedJobs());

const RUN_WARNINGS = {
  sync: "Files in the destination that aren't in the source will be deleted.",
  move: "Files are deleted from the source after they're copied.",
  bisync: "Changes and deletions on either side are copied to the other side.",
};

const confirmUi = {
  root: document.getElementById("run-confirm"),
  card: document.querySelector("#run-confirm .popup-card"),
  title: document.getElementById("run-confirm-title"),
  message: document.getElementById("run-confirm-message"),
  command: document.getElementById("run-confirm-command"),
  copy: document.getElementById("run-confirm-copy"),
  remember: document.getElementById("run-confirm-remember"),
  cancel: document.getElementById("run-confirm-cancel"),
  start: document.getElementById("run-confirm-start"),
  backdrop: document.getElementById("run-confirm-backdrop"),
};
let confirmDone = null;

function finishConfirm(confirmed) {
  if (!confirmDone) {
    return;
  }
  const done = confirmDone;
  confirmDone = null;
  confirmUi.root.classList.add("hidden");
  confirmUi.root.setAttribute("aria-hidden", "true");
  done({ confirmed, remember: confirmed && confirmUi.remember.checked });
}

function confirmRun(job, command) {
  const label = OPERATION_LABELS[job.operation] || job.operation;
  confirmUi.title.textContent = `Run this ${label.toLowerCase()}?`;
  confirmUi.message.textContent = RUN_WARNINGS[job.operation] || "This is the exact command Glasswing will run.";
  confirmUi.card.classList.add("is-warning");
  confirmUi.command.textContent = command;
  confirmUi.copy.textContent = "Copy";
  confirmUi.remember.checked = false;
  confirmUi.start.textContent = `Run ${label.toLowerCase()}`;
  confirmUi.root.classList.remove("hidden");
  confirmUi.root.setAttribute("aria-hidden", "false");
  confirmUi.cancel.focus();
  return new Promise((resolve) => {
    confirmDone = resolve;
  });
}

confirmUi.start.addEventListener("click", () => finishConfirm(true));
confirmUi.cancel.addEventListener("click", () => finishConfirm(false));
confirmUi.backdrop.addEventListener("click", () => finishConfirm(false));
confirmUi.root.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    event.stopPropagation();
    finishConfirm(false);
  }
});
confirmUi.copy.addEventListener("click", async () => {
  try {
    await navigator.clipboard.writeText(confirmUi.command.textContent);
    confirmUi.copy.textContent = "Copied";
  } catch {
    confirmUi.copy.textContent = "Couldn't copy";
  }
});

let startingJob = false;

elements.runJob.addEventListener("click", async () => {
  const source = elements.source.value.trim();
  const destination = elements.destination.value.trim();

  if (!source || !destination) {
    setStatus("Source and destination are required.", "error", { hideAfter: 5000 });
    return;
  }
  if (startingJob) {
    return;
  }

  const job = {
    operation,
    source,
    destination,
    dryRun: elements.dryRun.checked,
    deleteExcluded: elements.deleteExcluded.checked,
    resync: operation === "bisync" && elements.resync.checked,
    extraFlags: parseFlags(elements.extraFlags.value),
    extraArgs: elements.extraFlags.value.trim(),
  };

  startingJob = true;
  try {
    const preview = await window.rcloneGui.previewJobCommand(job);
    if (preview.needsCheck && !preview.approved) {
      const choice = await confirmRun(job, preview.command);
      if (!choice.confirmed) {
        return;
      }
      if (choice.remember) {
        await window.rcloneGui.approveJobCommand(job).catch(() => {});
      }
    }
  } catch (error) {
    setStatus(error.message, "error");
    return;
  } finally {
    startingJob = false;
  }

  setRunning(true);
  try {
    const result = await window.rcloneGui.startJob(job);

    activeJobId = result.id;
    outputPanel.startJob({ operation, source, destination });
    setStatus("Job running.", "running", { hideAfter: 5000 });
  } catch (error) {
    setRunning(false);
    setStatus(error.message, "error");
  }
});

elements.stopJob.addEventListener("click", async () => {
  setStatus("Stopping job…", "running", { hideAfter: 5000 });
  await window.rcloneGui.stopJob();
});

function adoptJob(job) {
  if (!job || activeJobId !== null || startingJob) {
    return;
  }
  activeJobId = job.id;
  setRunning(true);
  outputPanel.startJob({ operation: job.operation, source: job.source, destination: job.destination });
  const label = job.name ? `“${job.name}”` : "A scheduled job";
  setStatus(`${label} is running.`, "running", { hideAfter: 5000 });
}

window.rcloneGui?.onJobStarted((job) => {
  if (job.scheduled) {
    adoptJob(job);
  }
});

window.rcloneGui?.onSchedulesChanged(() => renderSavedJobs());

window.rcloneGui?.onJobOutput(({ id, text, skipped }) => {
  if (id === activeJobId) {
    outputPanel.appendOutput(text, skipped);
  }
});

window.rcloneGui?.onJobFinished(({ id, success, message, cancelled, needsResync }) => {
  if (id !== activeJobId) {
    return;
  }
  outputPanel.flush();
  activeJobId = null;
  setRunning(false);
  outputPanel.finishJob({ success, message, cancelled });
  const tone = cancelled ? "running" : success ? "success" : "error";
  setStatus(message, tone, { hideAfter: 5000 });
  if (needsResync && operation === "bisync") {
    elements.resync.checked = true;
  } else if (success) {
    elements.resync.checked = false;
  }
  window.Toast.show({
    key: "job-finished",
    title: cancelled ? "Job cancelled" : success ? "Job completed" : "Job failed",
    text: message,
    tone: cancelled ? "info" : success ? "success" : "error",
    duration: success || cancelled ? 6000 : 15000,
  });
  window.JobMeters.refresh();
});

async function init() {
  setOperation("copy");
  moveNavIndicator({ animate: false });
  applyTextSize(Number(localStorage.getItem(TEXT_SIZE_KEY)) || 100, { persist: false });

  if (!window.rcloneGui) {
    elements.version.textContent = "bridge unavailable";
    setStatus("Restart the app to reload the interface.", "error");
    elements.runJob.disabled = true;
    return;
  }

  elements.appVersion.textContent = `v${await window.rcloneGui.getAppVersion()}`;
  await connectRclone();
}

async function connectRclone() {
  try {
    elements.version.textContent = await window.rcloneGui.getRcloneVersion();
  } catch (error) {
    elements.runJob.disabled = true;
    if (await window.rcloneGui.isRcloneMissing()) {
      elements.version.textContent = "rclone not found";
      elements.version.title = "Install rclone";
      setStatus("Glasswing needs rclone. Click “rclone not found” at the top left to install it.", "error");
      window.RcloneSetup.start(() => {
        elements.version.title = "Check for rclone updates";
        elements.runJob.disabled = activeJobId !== null;
        setStatus("");
        void connectRclone();
      });
    } else {
      elements.version.textContent = "rclone isn't working";
      setStatus(`rclone didn't start: ${error.message}`, "error");
    }
    return;
  }

  await Promise.all([loadRemotes(), loadSavedJobs()]);
  window.JobMeters.update();
  adoptJob(await window.rcloneGui.getActiveJob().catch(() => null));
}

void init();
