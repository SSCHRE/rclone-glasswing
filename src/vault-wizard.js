(() => {
  const LOCAL = "";
  const MIN_PASSWORD = 8;
  const NAME_PATTERN = /^[a-zA-Z0-9][a-zA-Z0-9_-]*$/;
  const STRENGTHS = ["Too short", "Weak", "Okay", "Good", "Strong"];
  const PASSWORD_CHARS = "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789-_!@#%+=";
  const DONE_ICON = `
    <svg viewBox="0 0 24 24" aria-hidden="true">
      <rect x="4.5" y="10.5" width="15" height="10.5" rx="2.5" />
      <path d="M8 10.5V7.5a4 4 0 0 1 8 0v3" />
      <path class="vault-done-check" pathLength="1" d="M9.2 15.6l2 2 3.6-3.8" />
    </svg>`;

  let state = null;
  let hooks = null;
  let refs = {};
  let inspectTimer = null;
  let inspectToken = 0;

  function el(tag, className = "", ...children) {
    const node = document.createElement(tag);
    node.className = className;
    node.append(...children.filter((child) => child != null));
    return node;
  }

  function button(label, className, onClick) {
    const node = el("button", `btn ${className}`, label);
    node.type = "button";
    node.addEventListener("click", onClick);
    return node;
  }

  function textInput(value, onInput, type = "text") {
    const node = el("input");
    node.type = type;
    node.value = value;
    node.autocomplete = type === "password" ? "new-password" : "off";
    node.spellcheck = false;
    node.addEventListener("input", () => onInput(node.value));
    return node;
  }

  function help(text = "") {
    return el("span", "field-help vault-help", text);
  }

  function field(label, control, ...extra) {
    const node = el("div", "rm-field", el("span", "field-label", label), control, ...extra);
    const input = control.matches("input, select") ? control : control.querySelector("input");
    input.setAttribute("aria-label", label);
    return node;
  }

  function check(title, text, checked, onChange) {
    const input = el("input");
    input.type = "checkbox";
    input.checked = checked;
    input.addEventListener("change", () => onChange(input.checked));
    return el(
      "label",
      "run-confirm-remember vault-check",
      input,
      el("span", "", el("span", "vault-check-title", title), text ? el("span", "vault-check-help", text) : null),
    );
  }

  function storageRemotes() {
    return hooks.remotes().filter((entry) => entry.type !== "crypt");
  }

  function isTaken(name) {
    return hooks.remotes().some((entry) => entry.name === name);
  }

  function suggestName() {
    const clean = `${state.remote}-vault`.replace(/[^a-zA-Z0-9_-]/g, "-").replace(/^[-_]+/, "");
    const base = state.remote === LOCAL ? "vault" : clean;
    let name = base;
    for (let index = 2; isTaken(name); index += 1) {
      name = `${base}-${index}`;
    }
    return name;
  }

  function nameProblem() {
    if (!NAME_PATTERN.test(state.name)) {
      return "Use letters, numbers, _ or -, starting with a letter or number.";
    }
    return isTaken(state.name) ? `There's already a remote called "${state.name}".` : "";
  }

  function target() {
    return { remote: state.remote || null, folder: state.folder };
  }

  function trimSlashes(path) {
    const isSlash = (character) => character === "/" || character === "\\";
    let start = 0;
    let end = path.length;
    while (start < end && isSlash(path[start])) {
      start += 1;
    }
    while (end > start && isSlash(path[end - 1])) {
      end -= 1;
    }
    return path.slice(start, end);
  }

  function targetLabel() {
    return state.remote === LOCAL ? state.folder : `${state.remote}:${trimSlashes(state.folder)}`;
  }

  function isExisting() {
    return Boolean(state.inspect.result?.looksLikeVault);
  }

  function strengthOf(password) {
    if (password.length < MIN_PASSWORD) {
      return 0;
    }
    if (/^(.)\1+$/.test(password) || /^(?:password|qwerty|12345678)/i.test(password)) {
      return 1;
    }
    const kinds = [/[a-z]/, /[A-Z]/, /\d/, /[^a-zA-Z\d]/].filter((pattern) => pattern.test(password)).length;
    const varied = kinds >= 3 || password.length >= 24;
    return 1 + Number(password.length >= 12) + Number(password.length >= 16) + Number(varied);
  }

  function generatePassword() {
    const values = crypto.getRandomValues(new Uint32Array(22));
    return Array.from(values, (value) => PASSWORD_CHARS[value % PASSWORD_CHARS.length]).join("");
  }

  function inspect() {
    clearTimeout(inspectTimer);
    const token = ++inspectToken;
    const ready = state.remote !== LOCAL || state.folder;
    state.inspect = { status: ready ? "checking" : "idle" };
    update();
    if (!ready) {
      return;
    }
    inspectTimer = setTimeout(async () => {
      let inspected;
      try {
        inspected = { status: "done", result: await window.rcloneGui.inspectVaultTarget(target()) };
      } catch (error) {
        inspected = { status: "error", error: error.message || "Couldn't check that folder." };
      }
      if (token === inspectToken) {
        state.inspect = inspected;
        update();
      }
    }, 450);
  }

  function describeTarget() {
    const { status, result, error } = state.inspect;
    if (status === "checking") {
      return ["", `Checking ${targetLabel()}…`];
    }
    if (status === "error") {
      return ["is-error", error];
    }
    if (status !== "done") {
      return ["", ""];
    }
    if (result.state === "missing") {
      return ["is-success", "This folder doesn't exist yet, it gets created for you."];
    }
    if (result.state === "empty") {
      return ["is-success", "This folder is empty. Good to go."];
    }
    if (result.looksLikeVault) {
      return ["is-info", "This already looks like a vault. Use the passwords and settings you made it with and it'll unlock."];
    }
    const items = `${result.count} regular item${result.count === 1 ? "" : "s"}`;
    return ["is-warning", `This folder already has ${items}. Those stay unencrypted and won't show up in the vault, so a new folder is usually the better pick.`];
  }

  function goTo(step) {
    const direction = step > state.step ? "is-forward" : "is-back";
    state.step = step;
    render(direction);
  }

  function stepper() {
    const labels = ["Location", "Password", isExisting() ? "Unlock" : "Create"];
    return el("ol", "vault-steps", ...labels.map((label, index) => {
      const done = index < state.step;
      const step = el("li", "vault-step", el("span", "vault-step-number", done ? "✓" : String(index + 1)), label);
      step.classList.toggle("is-done", done);
      if (index === state.step) {
        step.classList.add("is-active");
        step.setAttribute("aria-current", "step");
      }
      return step;
    }));
  }

  function actions(backLabel, onBack, nextLabel, onNext) {
    refs.back = button(backLabel, "btn-ghost", onBack);
    refs.next = button(nextLabel, "btn-run rm-create-btn", onNext);
    return el("div", "rm-add-actions", el("span", "rm-spacer"), refs.back, refs.next);
  }

  function folderField() {
    if (state.remote !== LOCAL) {
      const input = textInput(state.folder, (value) => {
        state.folder = value.trim();
        inspect();
      });
      input.placeholder = "vault";
      return field("Folder", input, help(`Where on ${state.remote} the encrypted files go. It's created if it doesn't exist yet.`));
    }
    const input = textInput(state.folder, () => {});
    input.readOnly = true;
    input.placeholder = "No folder picked yet";
    const pick = async () => {
      const run = state;
      const folder = await window.rcloneGui.pickFolder();
      if (folder && run === state) {
        state.folder = folder;
        input.value = folder;
        inspect();
      }
    };
    input.addEventListener("click", () => void pick());
    const row = el("div", "vault-row", input, button("Browse", "btn-ghost", () => void pick()));
    return field("Folder", row, help("The encrypted files go straight into this folder. An empty or new one works best."));
  }

  function locationStep() {
    const location = el("select");
    for (const entry of storageRemotes()) {
      location.add(new Option(`${entry.name} (${entry.type})`, entry.name));
    }
    location.add(new Option("This computer", LOCAL));
    location.value = state.remote;
    location.addEventListener("change", () => {
      state.remote = location.value;
      state.folder = state.remote === LOCAL ? "" : "vault";
      if (!state.named) {
        state.name = suggestName();
      }
      render();
      inspect();
    });

    const name = textInput(state.name, (value) => {
      state.name = value.trim();
      state.named = true;
      update();
    });
    refs.nameHelp = help();
    refs.targetNote = el("p", "rm-message");
    refs.targetNote.setAttribute("role", "status");
    refs.focus = location;

    return [
      el("p", "vault-text", "A vault encrypts your files on this computer before they leave it, so the storage provider only ever sees scrambled data. It shows up as its own remote."),
      field("Store it on", location),
      folderField(),
      field("Vault name", name, refs.nameHelp),
      refs.targetNote,
      actions("Cancel", () => hooks.onCancel(), "Next", () => goTo(1)),
    ];
  }

  function strengthMeter() {
    const label = el("span", "field-help");
    const bars = el("span", "vault-strength-bars", el("i"), el("i"), el("i"), el("i"));
    const meter = el("div", "vault-strength", bars, label);
    refs.paintStrength = () => {
      const score = strengthOf(state.password);
      meter.dataset.score = String(score);
      label.textContent = state.password ? STRENGTHS[score] : `At least ${MIN_PASSWORD} characters`;
    };
    return meter;
  }

  function passwordStep() {
    const existing = isExisting();
    const type = state.reveal ? "text" : "password";
    const password = textInput(state.password, (value) => {
      state.password = value;
      refs.copy?.classList.add("hidden");
      update();
    }, type);
    const confirm = textInput(state.confirm, (value) => {
      state.confirm = value;
      update();
    }, type);
    const second = textInput(state.password2, (value) => {
      state.password2 = value;
    }, type);
    refs.focus = password;

    const setReveal = (reveal) => {
      state.reveal = reveal;
      for (const input of [password, confirm, second]) {
        input.type = reveal ? "text" : "password";
      }
      refs.reveal.textContent = reveal ? "Hide" : "Show";
    };
    refs.reveal = button(state.reveal ? "Hide" : "Show", "btn-ghost", () => setReveal(!state.reveal));
    const row = el("div", "vault-row", password, refs.reveal);

    if (!existing) {
      refs.copy = button("Copy", "btn-ghost hidden", async () => {
        const { copy } = refs;
        try {
          await navigator.clipboard.writeText(state.password);
          copy.textContent = "Copied";
        } catch {
          copy.textContent = "Copy failed";
        }
        setTimeout(() => {
          copy.textContent = "Copy";
        }, 1500);
      });
      const generate = button("Generate", "btn-ghost", () => {
        state.password = generatePassword();
        state.confirm = state.password;
        password.value = state.password;
        confirm.value = state.password;
        setReveal(true);
        refs.copy.classList.remove("hidden");
        update();
      });
      row.append(generate, refs.copy);
    }

    const summary = el("summary", "", existing ? "Vault settings" : "More options");
    summary.insertAdjacentHTML("beforeend", '<svg class="icon icon-sm chevron" aria-hidden="true"><use href="#i-chevron-right" /></svg>');
    const more = el(
      "details",
      "collapsible",
      summary,
      el(
        "div",
        "vault-more",
        field(
          "Second password (optional)",
          second,
          help(existing
            ? "Only if you set one when you made the vault."
            : "Rclone calls this a salt. It makes the vault harder to crack, but you need both passwords to get back in."),
        ),
        check(
          "Hide file and folder names",
          existing ? "Match what you picked when you made the vault." : "What's inside the files is encrypted either way.",
          state.hideNames,
          (checked) => {
            state.hideNames = checked;
          },
        ),
      ),
    );
    more.open = existing || Boolean(state.password2) || !state.hideNames;

    const parts = [field(existing ? "Vault password" : "Password", row, existing ? null : strengthMeter())];
    if (!existing) {
      refs.confirmHelp = help();
      parts.push(field("Type it again", confirm, refs.confirmHelp));
    }
    return [...parts, more, actions("Back", () => goTo(0), "Next", () => goTo(2))];
  }

  function reviewStep() {
    const existing = isExisting();
    const rows = [
      ["Name", state.name],
      ["Encrypted files go to", targetLabel()],
      ["File names", state.hideNames ? "Hidden" : "Visible"],
      ["Second password", state.password2 ? "Set" : "Not set"],
    ];
    const parts = [
      el("dl", "vault-summary", ...rows.map(([label, value]) => el("div", "", el("dt", "", label), el("dd", "", value)))),
    ];
    if (!existing) {
      parts.push(
        el(
          "p",
          "rm-message is-warning",
          el("strong", "", "There's no password reset."),
          " If you forget the password and lose your rclone config, nobody can get these files back, not even rclone. Put it in a password manager now.",
        ),
        check("I've saved my password somewhere safe", "", state.acknowledged, (checked) => {
          state.acknowledged = checked;
          update();
        }),
      );
    }
    refs.error = el("p", "rm-message is-error hidden");
    refs.error.setAttribute("role", "alert");
    return [...parts, refs.error, actions("Back", () => goTo(1), "", () => void create())];
  }

  function doneStep() {
    const icon = el("span", "vault-done-icon");
    icon.innerHTML = DONE_ICON;
    const { name } = state;
    refs.focus = button("Browse files", "btn-run rm-create-btn", () => hooks.onBrowse(name));
    return [
      el(
        "div",
        "vault-done",
        icon,
        el("h3", "rm-add-title", "Vault ready"),
        el("p", "vault-text", `Anything you put in ${name} gets encrypted on the way in. Browse it or use it in jobs like any other remote.`),
        el("div", "rm-add-actions", button("Open settings", "btn-ghost", () => hooks.onOpen(name)), refs.focus),
      ),
    ];
  }

  function render(direction = "") {
    refs = {};
    const parts = [locationStep, passwordStep, reviewStep, doneStep][state.step]();
    const { container } = hooks;
    if (state.step === 3) {
      container.replaceChildren(...parts);
    } else {
      const title = isExisting() && state.step > 0 ? "Unlock an existing vault" : "New private vault";
      container.replaceChildren(el("h3", "rm-add-title", title), stepper(), ...parts);
    }
    container.classList.remove("is-forward", "is-back");
    if (direction) {
      void container.offsetWidth;
      container.classList.add(direction);
      container.parentElement.scrollTop = 0;
      refs.focus?.focus({ preventScroll: true });
    }
    update();
  }

  function updateLocation() {
    const problem = nameProblem();
    refs.nameHelp.textContent = problem || "This is what it's called in your remote list.";
    refs.nameHelp.classList.toggle("is-bad", Boolean(problem));
    const [tone, text] = describeTarget();
    refs.targetNote.className = `rm-message ${tone}`;
    refs.targetNote.classList.toggle("hidden", !text);
    refs.targetNote.textContent = text;
    refs.next.disabled = Boolean(problem) || state.inspect.status !== "done";
  }

  function updatePassword() {
    if (isExisting()) {
      refs.next.disabled = !state.password;
      return;
    }
    const same = state.confirm === state.password;
    refs.paintStrength();
    refs.confirmHelp.textContent = state.confirm && !same ? "The passwords don't match yet." : "";
    refs.confirmHelp.classList.toggle("is-bad", !same);
    refs.next.disabled = state.password.length < MIN_PASSWORD || !same;
  }

  function updateReview() {
    const existing = isExisting();
    const idle = existing ? "Unlock vault" : "Create vault";
    const working = existing ? "Unlocking…" : "Creating…";
    refs.next.textContent = state.busy ? working : idle;
    refs.next.disabled = state.busy || (!existing && !state.acknowledged);
    refs.back.disabled = state.busy;
  }

  function update() {
    [updateLocation, updatePassword, updateReview][state.step]?.();
  }

  function forgetPasswords() {
    state.password = "";
    state.confirm = "";
    state.password2 = "";
  }

  async function create() {
    state.busy = true;
    refs.error.classList.add("hidden");
    hooks.setBusy(true);
    update();
    try {
      const entries = await window.rcloneGui.createVault({
        target: target(),
        name: state.name,
        password: state.password,
        password2: state.password2,
        hideNames: state.hideNames,
      });
      await hooks.onCreated(entries);
      forgetPasswords();
      state.busy = false;
      hooks.setBusy(false);
      goTo(3);
    } catch (error) {
      state.busy = false;
      hooks.setBusy(false);
      refs.error.textContent = error.message || "Couldn't create the vault.";
      refs.error.classList.remove("hidden");
      update();
    }
  }

  function begin(options) {
    reset();
    hooks = options;
    const first = storageRemotes()[0];
    state = {
      step: 0,
      remote: first?.name || LOCAL,
      folder: first ? "vault" : "",
      name: "",
      named: false,
      password: "",
      confirm: "",
      password2: "",
      hideNames: true,
      reveal: false,
      acknowledged: false,
      busy: false,
      inspect: { status: "idle" },
    };
    state.name = suggestName();
    render();
    inspect();
    refs.focus.focus({ preventScroll: true });
    hooks.container.onkeydown = (event) => {
      if (event.key === "Enter" && event.target.matches("input:not([type=checkbox], [readonly])")) {
        event.preventDefault();
        refs.next?.click();
      }
    };
  }

  function reset() {
    if (!state) {
      return;
    }
    clearTimeout(inspectTimer);
    inspectToken += 1;
    forgetPasswords();
    state = null;
    refs = {};
    hooks.container.replaceChildren();
  }

  window.VaultWizard = { begin, reset };
})();
