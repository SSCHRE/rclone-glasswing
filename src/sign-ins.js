(() => {
  const bridge = window.rcloneGui;
  const START_DELAY_MS = 5000;
  const RETRY_MS = 60000;
  const COOLDOWN_MS = 60000;
  const FULL_CHECK_MS = 6 * 60 * 60 * 1000;
  const TOAST_MS = 14000;
  const TOAST_KEY = "sign-ins";

  const toggle = document.getElementById("sign-in-check");
  const manageButton = document.getElementById("manage-remotes");
  const states = new Map();
  const checkedAt = new Map();
  const announced = new Set();
  const waiting = new Set();

  let names = null;
  let enabled = false;
  let working = false;
  let fullCheckAt = 0;
  let timer = null;
  let reconnecting = false;

  function namesWith(...wanted) {
    return [...states].filter(([, entry]) => wanted.includes(entry.state)).map(([name]) => name);
  }

  function changed() {
    const expired = namesWith("expired");
    for (const name of announced) {
      if (!expired.includes(name)) {
        announced.delete(name);
      }
    }
    manageButton.classList.toggle("has-alert", expired.length > 0);
    manageButton.title = expired.length ? `Needs a new sign-in: ${expired.join(", ")}` : "";
    document.dispatchEvent(new CustomEvent("sign-ins-changed"));
  }

  function announce() {
    const fresh = namesWith("expired").filter((name) => !announced.has(name));
    if (!fresh.length || reconnecting || !document.hasFocus()) {
      return;
    }
    fresh.forEach((name) => announced.add(name));
    const toast = { key: TOAST_KEY, tone: "warning", duration: TOAST_MS };
    const [name] = fresh;
    if (fresh.length > 1) {
      window.Toast.show({
        ...toast,
        title: `${fresh.length} remotes need a new sign-in`,
        text: fresh.join(", "),
        action: { label: "Manage remotes", run: () => openRemoteManager() },
      });
    } else if (states.get(name).oauth) {
      window.Toast.show({
        ...toast,
        title: "Sign-in expired",
        text: `${name} needs you to sign in again.`,
        action: { label: "Reconnect", run: () => void reconnect(name) },
      });
    } else {
      window.Toast.show({
        ...toast,
        title: "Sign-in failed",
        text: `${name} didn't accept its key or password.`,
        action: { label: "Show remote", run: () => openRemoteManager(name) },
      });
    }
  }

  async function reconnect(name) {
    if (reconnecting) {
      return;
    }
    reconnecting = true;
    window.Toast.show({
      key: TOAST_KEY,
      title: `Signing in to ${name}`,
      text: "Finish signing in in your browser.",
      tone: "running",
      duration: 10 * 60 * 1000,
    });
    try {
      await bridge.reconnectRemote(name);
      markOk(name);
      check([name]);
      window.Toast.show({ key: TOAST_KEY, title: "Signed in again", text: `${name} is connected.` });
    } catch (error) {
      window.Toast.show({
        key: TOAST_KEY,
        title: `Couldn't sign in to ${name}`,
        text: error.message,
        tone: "error",
        duration: TOAST_MS,
      });
    }
    reconnecting = false;
  }

  async function checkOne({ name, oauth }) {
    const result = await bridge.checkSignIn(name).catch(() => null);
    if (!result || !enabled || !names.includes(name)) {
      return;
    }
    checkedAt.set(name, Date.now());
    states.set(name, { ...result, oauth });
    changed();
  }

  async function work() {
    clearTimeout(timer);
    if (working || !enabled || !waiting.size) {
      return;
    }
    if (activeJobId !== null) {
      timer = setTimeout(work, RETRY_MS);
      return;
    }
    working = true;
    const wanted = new Set(waiting);
    waiting.clear();
    try {
      const targets = (await bridge.listSignIns()).filter((target) => wanted.has(target.name));
      for (const target of targets) {
        if (enabled) {
          await checkOne(target);
        }
      }
    } catch {}
    working = false;
    announce();
    void work();
  }

  function check(list) {
    list.forEach((name) => waiting.add(name));
    void work();
  }

  function checkAll() {
    fullCheckAt = Date.now();
    check(names);
  }

  function recheck(list) {
    check(list.filter((name) => Date.now() - (checkedAt.get(name) || 0) >= COOLDOWN_MS));
  }

  function markOk(name) {
    const entry = states.get(name);
    if (entry && entry.state !== "ok") {
      states.set(name, { ...entry, state: "ok", message: "" });
      changed();
    }
  }

  async function start() {
    enabled = await bridge.getSignInCheck().catch(() => true);
    toggle.checked = enabled;
    setTimeout(checkAll, START_DELAY_MS);
  }

  function setRemotes(list) {
    const before = names;
    names = [...list];
    if (!before) {
      void start();
      return;
    }
    for (const name of states.keys()) {
      if (!names.includes(name)) {
        states.delete(name);
        checkedAt.delete(name);
      }
    }
    changed();
    if (fullCheckAt) {
      check(names.filter((name) => !before.includes(name)));
      recheck(namesWith("expired", "unreachable"));
    }
  }

  toggle.addEventListener("change", async () => {
    const wanted = toggle.checked;
    toggle.disabled = true;
    try {
      await bridge.setSignInCheck(wanted);
      enabled = wanted;
      if (enabled) {
        checkAll();
      } else {
        waiting.clear();
        states.clear();
        checkedAt.clear();
        window.Toast.hide(TOAST_KEY);
        changed();
      }
    } catch (error) {
      toggle.checked = !wanted;
      window.Toast.show({ key: TOAST_KEY, title: "Couldn't change the sign-in check", text: error.message, tone: "error" });
    }
    toggle.disabled = false;
  });

  window.addEventListener("focus", () => {
    if (!fullCheckAt) {
      return;
    }
    announce();
    if (Date.now() - fullCheckAt >= FULL_CHECK_MS) {
      checkAll();
    } else {
      recheck(namesWith("expired", "unreachable"));
    }
  });

  window.SignIns = {
    get: (name) => states.get(name) || null,
    markOk,
    recheck: (name) => recheck([name]),
    reconnected: (name) => {
      markOk(name);
      if (!namesWith("expired").length) {
        window.Toast.hide(TOAST_KEY);
      }
      check([name]);
    },
    setRemotes,
  };
})();
