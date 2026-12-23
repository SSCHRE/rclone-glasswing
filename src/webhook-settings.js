(() => {
  const $ = (id) => document.getElementById(id);
  const URL_PATTERN = /^https?:\/\/[^\s/?#]+/i;
  const URL_HINT = "Enter a full http:// or https:// address.";
  const HOOKS = [
    { key: "success", field: "onSuccess", event: "job.succeeded", label: "When a job finishes" },
    { key: "failure", field: "onFailure", event: "job.failed", label: "When a job fails" },
  ];

  const ui = {
    button: $("webhooks"),
    dialog: $("hook-dialog"),
    form: $("hook-form"),
    formats: [...document.querySelectorAll("#hook-format input")],
    error: $("hook-error"),
    cancel: $("hook-cancel"),
    save: $("hook-save"),
  };

  for (const hook of HOOKS) {
    hook.enabled = $(`hook-${hook.key}-enabled`);
    hook.fields = $(`hook-${hook.key}-fields`);
    hook.url = $(`hook-${hook.key}-url`);
    hook.test = $(`hook-${hook.key}-test`);
    hook.edit = $(`hook-${hook.key}-edit`);
    hook.result = $(`hook-${hook.key}-result`);
  }

  let busy = false;

  function setResult(element, text, tone) {
    element.textContent = text;
    element.classList.toggle("is-ok", tone === "ok");
    element.classList.toggle("is-error", tone === "error");
  }

  function selectedFormat() {
    return ui.formats.find((input) => input.checked)?.value || "json";
  }

  function render() {
    for (const hook of HOOKS) {
      hook.fields.classList.toggle("hidden", !hook.enabled.checked);
      hook.enabled.disabled = busy;
      hook.url.disabled = busy;
      hook.url.readOnly = hook.locked;
      hook.edit.classList.toggle("hidden", !hook.locked);
      hook.edit.disabled = busy;
      hook.test.disabled = busy || hook.testing;
    }
    ui.save.disabled = busy;
  }

  function fill(config) {
    for (const hook of HOOKS) {
      const target = config?.[hook.field] || {};
      hook.enabled.checked = Boolean(target.enabled);
      hook.url.value = target.url || "";
      hook.locked = Boolean(hook.url.value);
      setResult(hook.result, "", "");
    }
    const format = config?.format || "json";
    for (const input of ui.formats) {
      input.checked = input.value === format;
    }
    setResult(ui.error, "", "error");
    render();
  }

  async function open() {
    let config = null;
    try {
      config = await window.rcloneGui.getWebhooks();
    } catch {
      config = null;
    }
    fill(config);
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    const empty = HOOKS.find((hook) => hook.enabled.checked && !hook.locked);
    (empty?.url || HOOKS[0].enabled).focus();
  }

  function close() {
    if (busy) {
      return;
    }
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
    ui.button.focus({ preventScroll: true });
  }

  function readForm() {
    const config = { format: selectedFormat() };
    for (const hook of HOOKS) {
      config[hook.field] = { enabled: hook.enabled.checked, url: hook.url.value.trim() };
    }
    return config;
  }

  async function test(hook) {
    const url = hook.url.value.trim();
    if (!URL_PATTERN.test(url)) {
      setResult(hook.result, URL_HINT, "error");
      hook.url.focus();
      return;
    }
    hook.testing = true;
    render();
    setResult(hook.result, "Sending…", "");
    try {
      const { ok, status } = await window.rcloneGui.testWebhook(hook.event, url, selectedFormat());
      if (ok) {
        setResult(hook.result, `Test sent (HTTP ${status})`, "ok");
      } else {
        setResult(hook.result, `The server answered with HTTP ${status}.`, "error");
      }
    } catch (error) {
      setResult(hook.result, error.message || "Couldn't send the test.", "error");
    }
    hook.testing = false;
    render();
  }

  async function save() {
    if (busy) {
      return;
    }
    const config = readForm();
    for (const hook of HOOKS) {
      if (config[hook.field].enabled && !URL_PATTERN.test(config[hook.field].url)) {
        setResult(ui.error, `${hook.label}: enter a full http:// or https:// address.`, "error");
        hook.url.focus();
        return;
      }
    }
    busy = true;
    render();
    let failure = "";
    try {
      await window.rcloneGui.setWebhooks(config);
    } catch (error) {
      failure = error.message || "Couldn't save the webhooks.";
    }
    busy = false;
    render();
    if (failure) {
      setResult(ui.error, failure, "error");
    } else {
      close();
      window.Toast?.show({ title: "Webhooks saved", tone: "success", duration: 2500 });
    }
  }

  for (const hook of HOOKS) {
    hook.enabled.addEventListener("change", () => {
      render();
      if (hook.enabled.checked) {
        (hook.locked ? hook.test : hook.url).focus();
      }
    });
    hook.edit.addEventListener("click", () => {
      hook.locked = false;
      render();
      hook.url.focus();
      hook.url.select();
    });
    hook.url.addEventListener("input", () => setResult(hook.result, "", ""));
    hook.test.addEventListener("click", () => void test(hook));
  }
  ui.button.addEventListener("click", () => void open());
  ui.cancel.addEventListener("click", close);
  $("hook-backdrop").addEventListener("click", close);
  ui.form.addEventListener("submit", (event) => {
    event.preventDefault();
    void save();
  });
  ui.dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      close();
    }
  });
})();
