(() => {
  const bridge = window.rcloneGui;
  if (!bridge) {
    return;
  }

  const STARTUP_DELAY_MS = 5000;
  const RECHECK_MS = 24 * 60 * 60 * 1000;
  const $ = (id) => document.getElementById(id);

  const ui = {
    root: $("update-dialog"),
    title: $("update-title"),
    current: $("update-current"),
    latest: $("update-latest"),
    date: $("update-date"),
    progress: $("update-progress"),
    track: $("update-track"),
    fill: $("update-fill"),
    progressText: $("update-progress-text"),
    note: $("update-note"),
    error: $("update-error"),
    notes: $("update-notes"),
    skip: $("update-skip"),
    later: $("update-later"),
    go: $("update-go"),
  };

  const app = {
    name: "Glasswing",
    button: $("app-version"),
    skipKey: "glasswing.skippedUpdate",
    check: () => bridge.checkAppUpdate(),
    info: null,
    phase: "available",
    error: "",
    progress: null,
    checking: false,
  };

  const rclone = {
    name: "rclone",
    button: $("rclone-version"),
    skipKey: "glasswing.skippedRcloneUpdate",
    check: () => bridge.checkRcloneUpdate(),
    info: null,
    phase: "available",
    error: "",
    checking: false,
  };

  let shown = null;

  function formatMegabytes(bytes) {
    return `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
  }

  function isLocked() {
    return shown?.phase === "installing";
  }

  function primaryLabel(target) {
    if (target === rclone) {
      return target.phase === "installing" ? "Updating…" : "Update rclone";
    }
    if (!target.info.canInstall) {
      return "View release";
    }
    const labels = {
      available: app.error ? "Try again" : "Download and install",
      downloading: "Downloading…",
      ready: "Restart to update",
      installing: "Restarting…",
    };
    return labels[target.phase];
  }

  function render() {
    if (!shown) {
      return;
    }
    const { info, phase, error } = shown;
    const busy = phase === "downloading" || phase === "installing";
    if (shown === rclone) {
      ui.title.textContent = "rclone update available";
    } else {
      ui.title.textContent = phase === "ready" || phase === "installing" ? "Ready to update" : "Update available";
    }
    ui.current.textContent = `v${info.current}`;
    ui.latest.textContent = `v${info.latest}`;
    const published = info.publishedAt ? new Date(info.publishedAt) : null;
    ui.date.textContent =
      published && !Number.isNaN(published.getTime())
        ? `Released ${published.toLocaleDateString(undefined, { dateStyle: "medium" })}`
        : "";

    ui.progress.classList.toggle("hidden", phase !== "downloading");
    if (phase === "downloading") {
      const { transferred = 0, total = 0, speed = 0 } = shown.progress || {};
      const percent = total ? Math.min(100, (transferred / total) * 100) : 0;
      ui.fill.style.width = `${percent}%`;
      ui.track.setAttribute("aria-valuenow", String(Math.round(percent)));
      ui.progressText.textContent = total
        ? `${formatMegabytes(transferred)} of ${formatMegabytes(total)} · ${formatMegabytes(speed)}/s`
        : "Starting the download…";
    }

    if (shown === rclone) {
      ui.note.textContent = "Glasswing replaces the rclone program in place. Your remotes stay as they are.";
    } else {
      ui.note.textContent = !info.canInstall || phase === "ready" ? info.note : "";
    }
    ui.error.textContent = error;
    ui.error.classList.toggle("hidden", !error);
    ui.notes.classList.toggle("hidden", shown === rclone || !info.canInstall);
    ui.skip.classList.toggle("hidden", busy || phase === "ready");
    ui.later.disabled = phase === "installing";
    ui.later.textContent = phase === "ready" || (shown === app && !info.canInstall) ? "Later" : "Not now";
    ui.go.disabled = busy;
    ui.go.textContent = primaryLabel(shown);
  }

  function open(target) {
    shown = target;
    render();
    ui.root.classList.remove("hidden");
    ui.root.setAttribute("aria-hidden", "false");
    (ui.go.disabled ? ui.later : ui.go).focus();
  }

  function close() {
    if (isLocked()) {
      return;
    }
    shown = null;
    ui.root.classList.add("hidden");
    ui.root.setAttribute("aria-hidden", "true");
  }

  function mark(target, visible) {
    target.button.classList.toggle("has-update", visible);
    target.button.title = visible
      ? `${target.name} v${target.info.latest} is available`
      : `Check for ${target === rclone ? "rclone " : ""}updates`;
  }

  function popupOpen() {
    return Boolean(document.querySelector(".popup-root:not(.hidden)"));
  }

  function isBusy(target) {
    return target.phase === "downloading" || target.phase === "installing";
  }

  async function check(target, { automatic = false } = {}) {
    if (target.checking || isBusy(target)) {
      return;
    }
    target.checking = true;
    target.button.classList.toggle("is-checking", !automatic);
    try {
      const info = await target.check();
      const isNew = info.latest !== target.info?.latest;
      target.info = info;
      target.phase = info.downloaded ? "ready" : "available";
      target.error = "";
      const skipped = automatic && localStorage.getItem(target.skipKey) === info.latest;
      mark(target, info.available && !skipped);
      if (!info.available) {
        if (!automatic) {
          showPopup({ title: "You're up to date", message: `${target.name} v${info.current} is the latest version.` });
        }
      } else if (!automatic || (target === app && isNew && !skipped && !popupOpen())) {
        open(target);
      }
    } catch (error) {
      if (!automatic) {
        showPopup({ title: "Update check failed", message: error.message, type: "error", autoClose: false });
      }
    } finally {
      target.checking = false;
      target.button.classList.remove("is-checking");
    }
  }

  async function downloadApp() {
    app.phase = "downloading";
    app.progress = null;
    app.error = "";
    render();
    try {
      app.info.latest = await bridge.downloadAppUpdate();
      app.phase = "ready";
      if (!shown && !popupOpen()) {
        open(app);
      }
    } catch (error) {
      app.phase = "available";
      app.error = error.message;
    }
    render();
  }

  async function installApp() {
    app.phase = "installing";
    app.error = "";
    render();
    try {
      await bridge.installAppUpdate();
    } catch (error) {
      app.phase = error.message.includes("download it again") ? "available" : "ready";
      app.error = error.message;
      render();
    }
  }

  async function installRclone() {
    rclone.phase = "installing";
    rclone.error = "";
    render();
    try {
      const version = await bridge.updateRclone();
      rclone.phase = "available";
      rclone.info = null;
      rclone.button.textContent = version;
      mark(rclone, false);
      close();
      showPopup({ title: "rclone updated", message: `You're now on ${version}.` });
    } catch (error) {
      rclone.phase = "available";
      rclone.error = error.message;
      render();
    }
  }

  ui.go.addEventListener("click", () => {
    if (shown === rclone) {
      void installRclone();
    } else if (!app.info.canInstall) {
      bridge.openReleasePage(app.info.latest).catch(() => {});
      close();
    } else if (app.phase === "ready") {
      void installApp();
    } else {
      void downloadApp();
    }
  });
  ui.later.addEventListener("click", close);
  $("update-backdrop").addEventListener("click", close);
  ui.notes.addEventListener("click", () => {
    bridge.openReleasePage(app.info.latest).catch(() => {});
  });
  ui.skip.addEventListener("click", () => {
    const target = shown;
    localStorage.setItem(target.skipKey, target.info.latest);
    mark(target, false);
    close();
  });

  window.addEventListener(
    "keydown",
    (event) => {
      if (event.key === "Escape" && shown) {
        event.stopPropagation();
        close();
      }
    },
    { capture: true },
  );

  for (const target of [app, rclone]) {
    target.button.addEventListener("click", () => {
      if (target === rclone && window.RcloneSetup.isMissing()) {
        window.RcloneSetup.open();
      } else if (isBusy(target) || target.phase === "ready") {
        open(target);
      } else {
        void check(target);
      }
    });
  }

  bridge.onAppUpdateProgress((progress) => {
    app.progress = progress;
    if (shown === app) {
      render();
    }
  });

  function checkAll() {
    void check(app, { automatic: true });
    void check(rclone, { automatic: true });
  }

  setTimeout(checkAll, STARTUP_DELAY_MS);
  setInterval(checkAll, RECHECK_MS);
})();
