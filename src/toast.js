(() => {
  const { el, icon } = window.BrowseKit;
  const stack = document.getElementById("transfer-stack");
  const ICONS = { success: "i-check", error: "i-alert", info: "i-info", running: "i-refresh", warning: "i-alert" };
  const DURATION_MS = 5000;
  const shown = new Map();

  function hide(key) {
    const toast = shown.get(key);
    if (!toast) {
      return;
    }
    clearTimeout(toast.timer);
    toast.root.remove();
    shown.delete(key);
  }

  function show({ title, text = "", tone = "success", action = null, duration = DURATION_MS, key = title }) {
    hide(key);
    const root = el("section", `toast is-${tone}`);
    root.setAttribute("role", tone === "error" ? "alert" : "status");
    const badge = el("span", "toast-icon");
    badge.append(icon(ICONS[tone] || ICONS.info, "icon icon-sm"));
    const body = el("div", "toast-body");
    body.append(el("p", "toast-title", title));
    if (text) {
      body.append(el("p", "toast-text", text));
    }
    if (action) {
      const button = el("button", "toast-action", action.label);
      button.addEventListener("click", () => {
        hide(key);
        action.run();
      });
      body.append(button);
    }
    const close = el("button", "toast-close");
    close.setAttribute("aria-label", "Dismiss");
    close.title = "Dismiss";
    close.append(icon("i-win-close", "icon icon-sm"));
    close.addEventListener("click", () => hide(key));
    root.append(badge, body, close);

    const toast = { root, timer: null };
    const schedule = () => {
      clearTimeout(toast.timer);
      toast.timer = setTimeout(() => hide(key), duration);
    };
    root.addEventListener("mouseenter", () => clearTimeout(toast.timer));
    root.addEventListener("mouseleave", schedule);
    shown.set(key, toast);
    stack.append(root);
    schedule();
  }

  window.Toast = { show, hide };
})();
