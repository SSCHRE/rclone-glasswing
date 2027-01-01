(() => {
  const bridge = window.rcloneGui;
  if (!bridge) {
    return;
  }

  const { formatBytes } = window.BrowseKit;
  const $ = (id) => document.getElementById(id);

  const ui = {
    root: $("rclone-setup"),
    card: $("rclone-setup-form"),
    title: $("rclone-setup-title"),
    text: $("rclone-setup-text"),
    choices: $("rclone-setup-choices"),
    progress: $("rclone-setup-progress"),
    track: $("rclone-setup-track"),
    fill: $("rclone-setup-fill"),
    progressText: $("rclone-setup-progress-text"),
    error: $("rclone-setup-error"),
    page: $("rclone-setup-page"),
    cancel: $("rclone-setup-cancel"),
    go: $("rclone-setup-go"),
  };

  const TEXTS = {
    ask: {
      title: "Glasswing needs rclone",
      text: "Glasswing uses rclone to reach your files, and it isn't on this computer yet. Who should be able to use it?",
    },
    installing: { title: "Installing rclone", text: "This only happens once." },
    failed: {
      title: "Couldn't install rclone",
      text: "Glasswing can't do much without it. Try again, or install it yourself and restart Glasswing.",
    },
  };

  let missing = false;
  let phase = "ask";
  let cancelled = false;
  let progress = null;
  let problem = "";
  let onReady = () => {};

  function wantsPath() {
    return ui.choices.querySelector("input:checked").value === "path";
  }

  function progressLabel() {
    if (!progress) {
      return "Looking for the latest version…";
    }
    const { transferred, total, speed } = progress;
    if (transferred >= total) {
      return "Almost done…";
    }
    return `${formatBytes(transferred)} of ${formatBytes(total)} · ${formatBytes(speed)}/s`;
  }

  function render() {
    const installing = phase === "installing";
    ui.card.classList.toggle("success", phase !== "failed");
    ui.card.classList.toggle("error", phase === "failed");
    ui.title.textContent = TEXTS[phase].title;
    ui.text.textContent = TEXTS[phase].text;
    ui.choices.classList.toggle("hidden", installing);
    ui.progress.classList.toggle("hidden", !installing);
    const percent = progress?.total ? Math.min(100, (progress.transferred / progress.total) * 100) : 0;
    ui.fill.style.width = `${percent}%`;
    ui.track.setAttribute("aria-valuenow", String(Math.round(percent)));
    ui.progressText.textContent = progressLabel();
    ui.error.textContent = problem;
    ui.error.classList.toggle("hidden", !problem);
    ui.page.classList.toggle("hidden", installing);
    ui.cancel.textContent = installing ? "Cancel" : "Not now";
    ui.go.textContent = phase === "failed" ? "Try again" : "Install";
    ui.go.classList.toggle("hidden", installing);
  }

  function show() {
    render();
    ui.root.classList.remove("hidden");
    ui.root.setAttribute("aria-hidden", "false");
    (phase === "installing" ? ui.cancel : ui.go).focus();
  }

  function hide() {
    ui.root.classList.add("hidden");
    ui.root.setAttribute("aria-hidden", "true");
  }

  function open() {
    if (phase === "installing" && cancelled) {
      window.Toast.show({ title: "Still cancelling the last download", text: "Try again in a moment.", tone: "info" });
      return;
    }
    if (phase === "failed") {
      phase = "ask";
      problem = "";
    }
    show();
  }

  function announce({ version, pathError }, onPath) {
    if (pathError) {
      window.Toast.show({
        title: "rclone only works in Glasswing",
        text: `Installed ${version}, but it couldn't be added to your PATH: ${pathError}`,
        tone: "error",
        duration: 15000,
      });
      return;
    }
    const terminal = navigator.userAgent.includes("Windows")
      ? "Open a new terminal to use it there."
      : "It's in ~/.local/bin, your terminal may only find it after you log in again.";
    window.Toast.show({ title: "rclone is ready", text: onPath ? `Installed ${version}. ${terminal}` : `Installed ${version}.` });
  }

  async function install() {
    if (phase === "installing") {
      return;
    }
    const onPath = wantsPath();
    phase = "installing";
    cancelled = false;
    progress = null;
    problem = "";
    show();
    try {
      const result = await bridge.installRclone(onPath);
      missing = false;
      phase = "ask";
      hide();
      announce(result, onPath);
      onReady();
    } catch (error) {
      if (cancelled) {
        phase = "ask";
        return;
      }
      phase = "failed";
      problem = error.message;
      show();
    }
  }

  function start(ready) {
    missing = true;
    onReady = ready;
    open();
  }

  ui.card.addEventListener("submit", (event) => {
    event.preventDefault();
    void install();
  });
  ui.cancel.addEventListener("click", () => {
    hide();
    if (phase === "installing") {
      cancelled = true;
      bridge.cancelRcloneInstall().catch(() => {});
    }
  });
  ui.page.addEventListener("click", () => {
    bridge.openRclonePage().catch(() => {});
  });
  ui.root.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      if (phase !== "installing") {
        hide();
      }
    }
  });

  bridge.onRcloneInstallProgress((next) => {
    progress = next;
    if (phase === "installing") {
      render();
    }
  });

  window.RcloneSetup = { start, open, isMissing: () => missing };
})();
