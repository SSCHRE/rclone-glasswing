(() => {
  const POPULAR_PROVIDERS = [
    "drive", "dropbox", "onedrive", "s3", "b2", "local", "sftp",
    "webdav", "box", "mega", "pcloud", "ftp", "crypt",
  ];

  const $ = (id) => document.getElementById(id);
  const ui = {
    root: $("remote-manager"),
    card: document.querySelector(".rm-card"),
    configPath: $("rm-config-path"),
    list: $("rm-list"),
    listEmpty: $("rm-list-empty"),
    addBtn: $("rm-add"),
    vaultBtn: $("rm-vault"),
    panelVault: $("rm-panel-vault"),
    refreshBtn: $("rm-refresh"),
    panelEmpty: $("rm-panel-empty"),
    panelDetail: $("rm-panel-detail"),
    panelAdd: $("rm-panel-add"),
    detailAvatar: $("rm-detail-avatar"),
    detailName: $("rm-detail-name"),
    detailType: $("rm-detail-type"),
    detailConfig: $("rm-detail-config"),
    detailMessage: $("rm-detail-message"),
    signInNote: $("rm-sign-in-note"),
    reconnectBtn: $("rm-reconnect"),
    deleteBtn: $("rm-delete"),
    confirm: $("rm-confirm"),
    confirmText: $("rm-confirm-text"),
    confirmCancel: $("rm-confirm-cancel"),
    confirmDelete: $("rm-confirm-delete"),
    createName: $("rm-create-name"),
    providerSearch: $("rm-provider-search"),
    providerSelect: $("rm-provider-select"),
    providerDescription: $("rm-provider-description"),
    providerForm: $("rm-provider-form"),
    showAdvanced: $("rm-show-advanced"),
    advancedToggle: document.querySelector(".rm-advanced-toggle"),
    createError: $("rm-create-error"),
    authorizeBtn: $("rm-authorize"),
    createCancel: $("rm-create-cancel"),
    createSubmit: $("rm-create-submit"),
    openWizard: $("rm-open-wizard"),
  };

  let entries = [];
  let providers = [];
  let selected = null;
  let busy = false;
  let onChanged = null;
  let onBrowse = null;

  function setBusy(next) {
    busy = next;
    for (const control of [
      ui.addBtn, ui.vaultBtn, ui.refreshBtn, ui.reconnectBtn, ui.deleteBtn, ui.confirmDelete,
      ui.createSubmit, ui.createCancel, ui.authorizeBtn,
    ]) {
      control.disabled = next;
    }
    ui.card.classList.toggle("is-busy", next);
  }

  function showMessage(node, text, tone = "") {
    node.textContent = text;
    node.className = `rm-message ${tone}`.trim();
    node.classList.toggle("hidden", !text);
  }

  function restart(node, className) {
    node.classList.remove(className);
    void node.offsetWidth;
    node.classList.add(className);
  }

  function hideUses() {
    window.RemoteMount.hide();
    window.RemoteShare.hide();
  }

  function useBadges(name) {
    return [window.RemoteMount.badge(name), window.RemoteShare.badge(name)].filter(Boolean).map((use) => {
      const badge = document.createElement("span");
      badge.className = "rm-use-badge";
      badge.title = use.title;
      badge.textContent = use.text || "";
      if (use.icon) {
        badge.append(window.BrowseKit.icon(use.icon, "icon icon-sm"));
      }
      return badge;
    });
  }

  function signInBadge(name) {
    const signIn = window.SignIns.get(name);
    const text = { expired: signIn?.oauth ? "Expired" : "Rejected", unreachable: "Offline" }[signIn?.state];
    if (!text) {
      return [];
    }
    const badge = document.createElement("span");
    badge.className = `rm-use-badge is-${signIn.state}`;
    badge.title = signIn.message;
    badge.textContent = text;
    return [badge];
  }

  function signInNote(name) {
    const { state, oauth, message } = window.SignIns.get(name) || {};
    if (state === "expired") {
      return oauth
        ? `The sign-in for ${name} has expired. Click Reconnect to use it again.`
        : `${name} didn't accept its key or password. Change it with the rclone config wizard, or delete the remote and add it again.`;
    }
    if (state === "unreachable") {
      return `Couldn't reach ${name} the last time it was checked. Check your connection.`;
    }
    return state === "error" ? `The last check of ${name} gave an error: ${message}` : "";
  }

  function renderSignInNote() {
    const expired = window.SignIns.get(selected)?.state === "expired";
    showMessage(ui.signInNote, selected ? signInNote(selected) : "", expired ? "is-warning" : "");
  }

  function showPanel(mode) {
    ui.panelEmpty.classList.toggle("hidden", mode !== "empty");
    ui.panelDetail.classList.toggle("hidden", mode !== "detail");
    ui.panelAdd.classList.toggle("hidden", mode !== "add");
    ui.panelVault.classList.toggle("hidden", mode !== "vault");
    if (mode !== "vault") {
      window.VaultWizard.reset();
    }
    if (mode !== "detail") {
      hideUses();
    }
    const panel = { empty: ui.panelEmpty, detail: ui.panelDetail, add: ui.panelAdd, vault: ui.panelVault }[mode];
    restart(panel, "is-entering");
  }

  function paintAvatar(node, name) {
    let hue = 0;
    for (const char of name) {
      hue = (hue * 31 + char.charCodeAt(0)) % 360;
    }
    node.textContent = (/[a-z0-9]/i.exec(name)?.[0] || "?").toUpperCase();
    node.style.setProperty("--avatar-hue", String(hue));
  }

  function providerByName(name) {
    return providers.find((provider) => provider.Name === name) || null;
  }

  function usesOAuth(provider) {
    return provider?.Options?.some((option) => option.Name === "token") ?? false;
  }

  async function notifyChanged() {
    if (typeof onChanged === "function") {
      await onChanged(entries.map((entry) => entry.name));
    }
  }

  function renderList() {
    ui.list.innerHTML = "";
    ui.listEmpty.classList.toggle("hidden", entries.length > 0);

    entries.forEach((entry, index) => {
      const item = document.createElement("li");
      item.style.setProperty("--i", String(index));

      const button = document.createElement("button");
      button.type = "button";
      button.className = "rm-list-item";
      button.classList.toggle("is-selected", entry.name === selected);
      button.setAttribute("aria-current", String(entry.name === selected));

      const avatar = document.createElement("span");
      avatar.className = "rm-avatar";
      avatar.setAttribute("aria-hidden", "true");
      paintAvatar(avatar, entry.name);

      const name = document.createElement("span");
      name.className = "rm-list-name";
      name.textContent = entry.name;

      const type = document.createElement("span");
      type.className = "rm-type-badge";
      type.textContent = entry.type;

      button.append(avatar, name, ...signInBadge(entry.name), ...useBadges(entry.name), type);
      button.addEventListener("click", () => {
        if (!busy) {
          void selectRemote(entry.name);
        }
      });
      item.appendChild(button);
      ui.list.appendChild(item);
    });
  }

  async function refreshEntries({ keepSelection = true } = {}) {
    entries = await window.rcloneGui.listRemoteEntries();
    const keep = keepSelection && selected && entries.some((entry) => entry.name === selected);
    if (!keep) {
      selected = null;
    }
    renderList();
    if (keep) {
      await selectRemote(selected, { animate: false });
    } else if (ui.panelAdd.classList.contains("hidden") && ui.panelVault.classList.contains("hidden")) {
      showPanel("empty");
    }
  }

  function hideConfirm() {
    ui.confirm.classList.add("hidden");
  }

  async function selectRemote(name, { animate = true } = {}) {
    selected = name;
    renderList();
    hideConfirm();
    showMessage(ui.detailMessage, "");
    renderSignInNote();
    if (animate || ui.panelDetail.classList.contains("hidden")) {
      showPanel("detail");
    }

    const entry = entries.find((item) => item.name === name);
    paintAvatar(ui.detailAvatar, name);
    ui.detailName.textContent = name;
    ui.detailType.textContent = entry?.type || "unknown";
    ui.reconnectBtn.classList.toggle("hidden", !usesOAuth(providerByName(entry?.type)));
    window.RemoteMount.show(name);
    window.RemoteShare.show(name);
    ui.detailConfig.textContent = "Loading settings…";
    ui.detailConfig.classList.add("is-loading");

    try {
      const config = await window.rcloneGui.getRemoteRedacted(name);
      if (selected === name) {
        ui.detailConfig.textContent = config || "(no settings)";
      }
    } catch (error) {
      if (selected === name) {
        ui.detailConfig.textContent = error.message || "Couldn't load the settings.";
      }
    } finally {
      ui.detailConfig.classList.remove("is-loading");
    }
  }

  async function deleteSelected() {
    const name = selected;
    if (!name) {
      return;
    }
    setBusy(true);
    try {
      entries = await window.rcloneGui.deleteRemote(name);
      selected = null;
      hideConfirm();
      renderList();
      showPanel("empty");
      await notifyChanged();
    } catch (error) {
      hideConfirm();
      showMessage(ui.detailMessage, error.message || "Couldn't delete the remote.", "is-error");
    } finally {
      setBusy(false);
    }
  }

  async function reconnectSelected() {
    const name = selected;
    if (!name) {
      return;
    }
    setBusy(true);
    showMessage(ui.detailMessage, `Finish signing in to ${name} in your browser…`, "is-info");
    try {
      await window.rcloneGui.reconnectRemote(name);
      window.SignIns.reconnected(name);
      await selectRemote(name, { animate: false });
      showMessage(ui.detailMessage, `Reconnected ${name}.`, "is-success");
    } catch (error) {
      showMessage(ui.detailMessage, error.message || "Couldn't reconnect the remote.", "is-error");
    } finally {
      setBusy(false);
    }
  }

  function sortedProviders() {
    const rank = (name) => {
      const index = POPULAR_PROVIDERS.indexOf(name);
      return index === -1 ? Number.MAX_SAFE_INTEGER : index;
    };
    return [...providers].sort((a, b) => rank(a.Name) - rank(b.Name) || a.Name.localeCompare(b.Name));
  }

  function renderProviderOptions() {
    const query = ui.providerSearch.value.trim().toLowerCase();
    const filtered = sortedProviders().filter((provider) =>
      `${provider.Name} ${provider.Description || ""}`.toLowerCase().includes(query),
    );
    const current = ui.providerSelect.value;
    ui.providerSelect.innerHTML = "";

    for (const provider of filtered) {
      const option = document.createElement("option");
      option.value = provider.Name;
      option.textContent = `${provider.Name} — ${provider.Description || "Remote provider"}`;
      ui.providerSelect.appendChild(option);
    }

    if (filtered.length === 0) {
      const option = document.createElement("option");
      option.value = "";
      option.disabled = true;
      option.textContent = "No providers match your search";
      ui.providerSelect.appendChild(option);
    } else if (filtered.some((provider) => provider.Name === current)) {
      ui.providerSelect.value = current;
    } else {
      ui.providerSelect.selectedIndex = 0;
    }
    renderProviderForm();
  }

  function selectedProvider() {
    return providerByName(ui.providerSelect.value);
  }

  function matchProvider(providerConfig, nestedProvider) {
    if (!providerConfig) {
      return true;
    }
    if (!nestedProvider) {
      return false;
    }
    let config = String(providerConfig);
    const negate = config.startsWith("!");
    if (negate) {
      config = config.slice(1);
    }
    const matched = config.split(",").map((part) => part.trim()).includes(nestedProvider);
    return negate ? !matched : matched;
  }

  function nestedProviderValue(provider, previous) {
    if (Object.hasOwn(previous, "provider")) {
      return String(previous.provider || "");
    }
    const option = (provider?.Options || []).find((item) => item.Name === "provider");
    if (!option) {
      return "";
    }
    return option.DefaultStr || (option.Examples || []).find((example) => example.Value)?.Value || "";
  }

  function shouldShowOption(option, nestedProvider) {
    if (!option || option.Hide || option.Name === "type") {
      return false;
    }
    if (!matchProvider(option.Provider, nestedProvider)) {
      return false;
    }
    return option.Required || ui.showAdvanced.checked || !option.Advanced;
  }

  function hasAdvancedOptions(provider, nestedProvider) {
    return (provider?.Options || []).some(
      (option) =>
        option && !option.Hide && option.Name !== "type" && option.Advanced && !option.Required &&
        matchProvider(option.Provider, nestedProvider),
    );
  }

  function createOptionInput(option, nestedProvider, previous) {
    let input;
    const before = previous[option.Name];

    if (option.Examples?.length) {
      input = document.createElement("select");
      const examples = option.Examples.filter((example) => matchProvider(example.Provider, nestedProvider));
      if (!option.Exclusive && !option.Required) {
        const empty = document.createElement("option");
        empty.value = "";
        empty.textContent = option.DefaultStr ? `Default (${option.DefaultStr})` : "Select…";
        input.appendChild(empty);
      }
      for (const example of examples) {
        const item = document.createElement("option");
        item.value = example.Value;
        item.textContent = example.Help ? `${example.Value} — ${example.Help.split("\n")[0]}` : example.Value;
        input.appendChild(item);
      }
      if (before != null && before !== "") {
        input.value = String(before);
      } else if (option.Name === "provider" && nestedProvider) {
        input.value = nestedProvider;
      } else if (option.DefaultStr) {
        input.value = option.DefaultStr;
      } else if (option.Exclusive || option.Required) {
        const first = examples.find((example) => example.Value);
        if (first) {
          input.value = first.Value;
        }
      }
      if (option.Name === "provider") {
        input.addEventListener("change", renderProviderForm);
      }
    } else if (option.Type === "bool") {
      input = document.createElement("input");
      input.type = "checkbox";
      input.className = "switch";
      input.checked = typeof before === "boolean" ? before : option.Default === true || option.DefaultStr === "true";
    } else {
      input = document.createElement("input");
      input.type = option.IsPassword ? "password" : "text";
      input.spellcheck = false;
      input.autocomplete = "off";
      if (before != null && before !== "" && !option.IsPassword) {
        input.value = String(before);
      } else if (option.DefaultStr && !option.IsPassword) {
        input.value = option.DefaultStr;
      } else if (option.DefaultStr) {
        input.placeholder = `Default: ${option.DefaultStr}`;
      }
    }

    input.name = option.Name;
    input.dataset.option = option.Name;
    input.dataset.default = option.Type === "bool"
      ? String(option.Default === true || option.DefaultStr === "true")
      : String(option.DefaultStr ?? "");
    input.classList.add("rm-option-input");
    return input;
  }

  function renderProviderForm() {
    const provider = selectedProvider();
    const previous = collectOptions();
    ui.providerForm.innerHTML = "";
    showMessage(ui.createError, "");

    if (!provider) {
      ui.providerDescription.textContent = "";
      ui.authorizeBtn.classList.add("hidden");
      ui.advancedToggle.classList.add("hidden");
      return;
    }

    const nestedProvider = nestedProviderValue(provider, previous);
    ui.providerDescription.textContent = provider.Description || "";
    ui.authorizeBtn.classList.toggle("hidden", !usesOAuth(provider));

    const advanced = hasAdvancedOptions(provider, nestedProvider);
    ui.advancedToggle.classList.toggle("hidden", !advanced);
    if (!advanced) {
      ui.showAdvanced.checked = false;
    }

    for (const option of provider.Options || []) {
      if (!shouldShowOption(option, nestedProvider)) {
        continue;
      }
      const isBool = option.Type === "bool" && !option.Examples?.length;
      const field = document.createElement("label");
      field.className = isBool ? "rm-option rm-option-bool" : "rm-option";

      const text = document.createElement("span");
      text.className = "rm-option-text";
      const label = document.createElement("span");
      label.className = "field-label";
      label.textContent = option.Name.replaceAll("_", " ") + (option.Required ? " *" : "");
      text.appendChild(label);
      if (option.Help) {
        const help = document.createElement("span");
        help.className = "field-help";
        help.textContent = option.Help.split("\n")[0];
        help.title = option.Help;
        text.appendChild(help);
      }

      const input = createOptionInput(option, nestedProvider, previous);
      if (isBool) {
        field.append(text, input);
      } else {
        field.append(label, input);
        if (text.childElementCount > 1) {
          field.appendChild(text.lastChild);
        }
      }
      ui.providerForm.appendChild(field);
    }
  }

  function collectOptions() {
    const options = {};
    for (const input of ui.providerForm.querySelectorAll(".rm-option-input")) {
      const name = input.dataset.option;
      if (!name || input.disabled) {
        continue;
      }
      if (input.type === "checkbox") {
        options[name] = input.checked;
        continue;
      }
      const value = input.value.trim();
      if (value) {
        options[name] = value;
      }
    }
    return options;
  }

  function changedOptions() {
    const options = collectOptions();
    for (const input of ui.providerForm.querySelectorAll(".rm-option-input")) {
      const name = input.dataset.option;
      const value = input.type === "checkbox" ? String(input.checked) : input.value.trim();
      if (name in options && value === input.dataset.default) {
        delete options[name];
      }
    }
    return options;
  }

  function beginAdd() {
    selected = null;
    renderList();
    showPanel("add");
    showMessage(ui.createError, "");
    ui.createName.value = "";
    ui.providerSearch.value = "";
    ui.showAdvanced.checked = false;
    renderProviderOptions();
    ui.createName.focus();
  }

  function beginVault() {
    selected = null;
    renderList();
    showPanel("vault");
    window.VaultWizard.begin({
      container: ui.panelVault,
      remotes: () => entries,
      setBusy,
      onCancel: () => showPanel("empty"),
      onCreated: async (list) => {
        entries = list;
        renderList();
        await notifyChanged();
      },
      onOpen: (name) => void selectRemote(name),
      onBrowse: (name) => {
        close();
        onBrowse?.(name);
      },
    });
  }

  async function submitCreate() {
    const provider = selectedProvider();
    const name = ui.createName.value.trim();
    if (!name) {
      showMessage(ui.createError, "Give the remote a name.", "is-error");
      ui.createName.focus();
      return;
    }
    if (!provider) {
      showMessage(ui.createError, "Pick a provider.", "is-error");
      return;
    }

    setBusy(true);
    showMessage(ui.createError, "");
    try {
      entries = await window.rcloneGui.createRemote({ name, type: provider.Name, options: changedOptions() });
      await notifyChanged();
      await selectRemote(name);
      showMessage(ui.detailMessage, `Created ${name}.`, "is-success");
    } catch (error) {
      showMessage(ui.createError, error.message || "Couldn't create the remote.", "is-error");
    } finally {
      setBusy(false);
    }
  }

  async function authorize() {
    const provider = selectedProvider();
    if (!provider) {
      return;
    }
    setBusy(true);
    showMessage(ui.createError, "Finish signing in in your browser…", "is-info");
    try {
      const token = await window.rcloneGui.authorizeProvider(provider.Name);
      const tokenInput = ui.providerForm.querySelector('[data-option="token"]');
      if (tokenInput) {
        tokenInput.value = token;
      }
      showMessage(ui.createError, "Signed in. You can create the remote now.", "is-success");
    } catch (error) {
      showMessage(ui.createError, error.message || "Authorization failed.", "is-error");
    } finally {
      setBusy(false);
    }
  }

  async function open({ name = null, onChanged: changed, onBrowse: browse } = {}) {
    if (isOpen()) {
      if (name && !busy) {
        await selectRemote(name);
      }
      return;
    }
    onChanged = changed || null;
    onBrowse = browse || null;
    selected = null;
    ui.root.classList.remove("hidden");
    ui.root.setAttribute("aria-hidden", "false");
    void window.RemoteMount.load();
    void window.RemoteShare.load();
    restart(ui.card, "is-opening");
    restart(ui.list, "is-entering");
    showPanel("empty");
    ui.addBtn.focus();

    setBusy(true);
    try {
      const [path] = await Promise.all([
        window.rcloneGui.getConfigPath().catch((error) => error.message),
        window.rcloneGui.getConfigProviders().then((list) => {
          providers = list;
        }),
        refreshEntries({ keepSelection: false }),
      ]);
      ui.configPath.textContent = path;
      ui.configPath.title = path;
      if (entries.some((entry) => entry.name === name)) {
        void selectRemote(name);
      }
    } catch (error) {
      ui.configPath.textContent = error.message || "Couldn't load the rclone config.";
    } finally {
      setBusy(false);
    }
  }

  function close() {
    ui.root.classList.add("hidden");
    ui.root.setAttribute("aria-hidden", "true");
    selected = null;
    hideConfirm();
    hideUses();
    window.VaultWizard.reset();
  }

  function isOpen() {
    return !ui.root.classList.contains("hidden");
  }

  ui.addBtn.addEventListener("click", beginAdd);
  ui.vaultBtn.addEventListener("click", beginVault);
  ui.refreshBtn.addEventListener("click", async () => {
    setBusy(true);
    try {
      await refreshEntries();
      restart(ui.list, "is-entering");
      await notifyChanged();
    } finally {
      setBusy(false);
    }
  });
  ui.deleteBtn.addEventListener("click", () => {
    ui.confirmText.textContent = `Delete "${selected}"? This removes it from rclone.conf and can't be undone.`;
    ui.confirm.classList.remove("hidden");
    restart(ui.confirm, "is-entering");
    ui.confirmCancel.focus();
  });
  ui.confirmCancel.addEventListener("click", hideConfirm);
  ui.confirmDelete.addEventListener("click", () => void deleteSelected());
  ui.reconnectBtn.addEventListener("click", () => void reconnectSelected());
  ui.createCancel.addEventListener("click", () => {
    if (selected) {
      void selectRemote(selected);
    } else {
      showPanel("empty");
    }
  });
  ui.createSubmit.addEventListener("click", () => void submitCreate());
  ui.createName.addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      void submitCreate();
    }
  });
  ui.authorizeBtn.addEventListener("click", () => void authorize());
  ui.providerSearch.addEventListener("input", renderProviderOptions);
  ui.providerSelect.addEventListener("change", renderProviderForm);
  ui.showAdvanced.addEventListener("change", renderProviderForm);
  ui.openWizard.addEventListener("click", () => {
    window.rcloneGui.openRcloneConfig().catch((error) => {
      showMessage(ui.panelAdd.classList.contains("hidden") ? ui.detailMessage : ui.createError, error.message, "is-error");
    });
  });
  for (const closer of ui.root.querySelectorAll("[data-rm-close]")) {
    closer.addEventListener("click", () => {
      if (!busy) {
        close();
      }
    });
  }
  document.addEventListener("remote-use-changed", () => {
    if (isOpen()) {
      renderList();
    }
  });
  document.addEventListener("sign-ins-changed", () => {
    if (isOpen()) {
      renderList();
      renderSignInNote();
    }
  });
  document.addEventListener("keydown", (event) => {
    const popupOpen = !document.getElementById("popup-root").classList.contains("hidden");
    if (event.key === "Escape" && isOpen() && !popupOpen && !busy) {
      if (!ui.confirm.classList.contains("hidden")) {
        hideConfirm();
      } else {
        close();
      }
    }
  });

  window.RemoteManager = { open, close, isOpen };
})();
