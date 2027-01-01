(() => {
  const { el, icon, plural } = window.BrowseKit;
  const $ = (id) => document.getElementById(id);
  const ui = {
    card: $("rm-share"),
    state: $("rm-share-state"),
    list: $("rm-share-list"),
    form: $("rm-share-form"),
    protocol: $("rm-share-protocol"),
    port: $("rm-share-port"),
    folder: $("rm-share-folder"),
    user: $("rm-share-user"),
    password: $("rm-share-password"),
    cache: $("rm-share-cache"),
    readOnly: $("rm-share-readonly"),
    network: $("rm-share-network"),
    hint: $("rm-share-hint"),
    go: $("rm-share-go"),
    confirm: $("rm-share-confirm"),
    confirmText: $("rm-share-confirm-text"),
    keep: $("rm-share-keep"),
    force: $("rm-share-force"),
    message: $("rm-share-message"),
  };
  const COPIED_MS = 1500;
  const LOST_MS = 9000;
  const MAX_PORT = 65535;
  const FIREWALL_NOTE = navigator.userAgent.includes("Windows") ? " Windows may ask if rclone is allowed on your network." : "";

  let status = null;
  let remote = null;
  let working = false;
  let portTouched = false;
  let cacheTouched = false;
  let asking = null;

  function sharesOf(name) {
    return status?.shares.filter((share) => share.remote === name) || [];
  }

  function protocol() {
    return status?.protocols.find((item) => item.id === ui.protocol.value) || null;
  }

  function announce() {
    document.dispatchEvent(new CustomEvent("remote-use-changed"));
  }

  function say(text, tone = "is-error") {
    ui.message.textContent = text;
    ui.message.className = `rm-message ${tone}`;
    ui.message.classList.toggle("hidden", !text);
  }

  function ask(port, pending) {
    asking = pending ? port : null;
    ui.confirm.classList.toggle("hidden", !pending);
    if (pending) {
      const files = `${plural(pending, "file")} ${pending === 1 ? "is" : "are"}`;
      ui.confirmText.textContent = `${files} still uploading. If you stop now, the upload continues the next time you share this on port ${port}.`;
      ui.keep.focus();
    }
  }

  function suggestPort() {
    const used = new Set(status.shares.map((share) => share.port));
    let port = protocol().port;
    while (used.has(port)) {
      port += 1;
    }
    return String(port);
  }

  function readPort() {
    const text = ui.port.value.trim();
    const port = Number(text);
    return /^\d{1,5}$/.test(text) && port >= 1 && port <= MAX_PORT ? port : null;
  }

  function access() {
    if (!ui.network.checked) {
      return { text: "Only programs on this computer can connect.", tone: "" };
    }
    const open = !ui.user.value.trim();
    if (open && !ui.readOnly.checked) {
      return { text: "Anyone on your network can change and delete these files. Add a username and password, or keep it read-only.", tone: "is-bad" };
    }
    if (open) {
      return { text: "Anyone on your network can see these files. Add a username and password to keep others out.", tone: "is-warn" };
    }
    return { text: `Other devices on your network can connect with this username and password.${FIREWALL_NOTE}`, tone: "" };
  }

  function problem() {
    if (readPort() === null) {
      return "The port has to be a number between 1 and 65535.";
    }
    const user = ui.user.value.trim();
    const password = ui.password.value;
    if (user && !password) {
      return "Add a password to go with the username.";
    }
    if (password && !user) {
      return "Add a username to go with the password.";
    }
    if (protocol()?.needsLogin && !user) {
      return `${protocol().label} needs a username and password.`;
    }
    return "";
  }

  function renderForm() {
    if (!status) {
      return;
    }
    if (!portTouched) {
      ui.port.value = suggestPort();
    }
    if (!cacheTouched) {
      ui.cache.value = ui.readOnly.checked ? "off" : "writes";
    }
    const missing = problem();
    const { text, tone } = access();
    ui.hint.textContent = missing || text;
    ui.hint.className = `field-help rm-use-hint ${missing ? "" : tone}`.trim();
    ui.go.textContent = working ? "Starting…" : "Start sharing";
    ui.go.disabled = working || Boolean(missing);
  }

  async function copyLink(share, button) {
    try {
      await navigator.clipboard.writeText(share.url);
      button.textContent = "Copied";
    } catch {
      button.textContent = "Copy failed";
    }
    setTimeout(() => {
      button.textContent = "Copy link";
    }, COPIED_MS);
  }

  function action(label, className, run) {
    const button = el("button", `btn ${className}`, label);
    button.addEventListener("click", () => run(button));
    return button;
  }

  function shareRow(share) {
    const row = el("li", "rm-share-row");
    const text = el("div", "rm-share-text");
    const facts = [
      share.label,
      share.folder || "whole remote",
      share.readOnly ? "read-only" : "read and write",
      share.network ? "your network" : "this computer only",
      share.user ? `login ${share.user}` : "no login",
    ];
    text.append(el("code", "rm-share-url", share.url), el("p", "field-help", facts.join(", ")));
    const actions = el("div", "rm-share-actions");
    actions.append(action("Copy link", "btn-ghost", (button) => void copyLink(share, button)));
    if (share.inBrowser) {
      actions.append(
        action("Open", "btn-ghost", () => {
          window.rcloneGui.openShare(share.port).catch((error) => say(error.message));
        }),
      );
    }
    const stopButton = action("Stop", "btn-stop rm-use-stop", () => void stop(share.port, false));
    stopButton.disabled = working;
    actions.append(stopButton);
    row.append(icon("i-share", "icon icon-sm"), text, actions);
    return row;
  }

  function render() {
    ui.card.classList.toggle("hidden", !remote || !status);
    if (!remote || !status) {
      return;
    }
    const shares = sharesOf(remote);
    ui.state.textContent = shares.length
      ? `${plural(shares.length, "share")} running`
      : "Let your TV, phone or another program open these files";
    ui.card.classList.toggle("is-on", shares.length > 0);
    ui.list.classList.toggle("hidden", !shares.length);
    ui.list.replaceChildren(...shares.map(shareRow));
    renderForm();
  }

  function accept(next) {
    status = next;
    if (ui.protocol.options.length !== status.protocols.length) {
      ui.protocol.replaceChildren(...status.protocols.map((item) => new Option(item.label, item.id)));
    }
    render();
    announce();
  }

  async function load() {
    try {
      accept(await window.rcloneGui.getShares());
    } catch {
      status = null;
      render();
    }
  }

  async function work(task) {
    const name = remote;
    if (!name || working) {
      return;
    }
    working = true;
    say("");
    render();
    let failure = "";
    try {
      await task(name);
    } catch (error) {
      failure = error.message || "Something went wrong.";
    }
    working = false;
    render();
    if (failure && remote === name) {
      say(failure);
    }
  }

  function start() {
    return work(async (name) => {
      const next = await window.rcloneGui.startShare({
        remote: name,
        folder: ui.folder.value,
        protocol: ui.protocol.value,
        port: readPort(),
        network: ui.network.checked,
        user: ui.user.value.trim(),
        password: ui.password.value,
        readOnly: ui.readOnly.checked,
        cacheMode: ui.cache.value,
      });
      if (remote === name) {
        clearForm();
      }
      accept(next);
    });
  }

  function stop(port, force) {
    return work(async (name) => {
      const result = await window.rcloneGui.stopShare(port, force);
      accept(result.shares);
      if (remote === name) {
        ask(port, result.pending);
      }
    });
  }

  function clearForm() {
    ui.folder.value = "";
    ui.user.value = "";
    ui.password.value = "";
    ui.readOnly.checked = true;
    ui.network.checked = false;
    portTouched = false;
    cacheTouched = false;
  }

  function reset() {
    say("");
    ask(null, 0);
    clearForm();
  }

  function show(name) {
    if (remote !== name) {
      reset();
      remote = name;
      ui.card.open = sharesOf(name).length > 0;
    }
    render();
    void load();
  }

  function hide() {
    reset();
    remote = null;
    render();
  }

  function badge(name) {
    const shares = sharesOf(name);
    return shares.length ? { icon: "i-share", title: shares.map((share) => `Shared on ${share.url}`).join("\n") } : null;
  }

  function lost({ remote: name, label, port, message }) {
    const text = `The ${label} share on port ${port} stopped. ${message}`;
    if (remote === name) {
      ask(null, 0);
      say(text);
    }
    window.Toast.show({ key: `share-${port}`, title: `Stopped sharing ${name}`, text, tone: "error", duration: LOST_MS });
  }

  ui.form.addEventListener("submit", (event) => {
    event.preventDefault();
    if (!problem()) {
      void start();
    }
  });
  ui.port.addEventListener("input", () => {
    portTouched = Boolean(ui.port.value.trim());
    if (portTouched) {
      renderForm();
    }
  });
  ui.protocol.addEventListener("change", () => {
    portTouched = false;
  });
  ui.cache.addEventListener("change", () => {
    cacheTouched = true;
  });
  ui.port.addEventListener("blur", renderForm);
  for (const input of [ui.protocol, ui.user, ui.password, ui.readOnly, ui.network]) {
    input.addEventListener("input", renderForm);
    input.addEventListener("change", renderForm);
  }
  ui.keep.addEventListener("click", () => ask(null, 0));
  ui.force.addEventListener("click", () => {
    const port = asking;
    ask(null, 0);
    void stop(port, true);
  });

  window.rcloneGui?.onSharesChanged((event) => {
    if (event) {
      lost(event);
    }
    void load();
  });

  window.RemoteShare = { badge, hide, load, show };
})();
