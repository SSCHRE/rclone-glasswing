(() => {
  const { formatBytes, nextId } = window.BrowseKit;
  const INPUT_DELAY_MS = 600;
  const MAX_AGE_MS = 5 * 60 * 1000;
  const LOCAL = /^([a-zA-Z]:[\\/]|\\\\|\/)/;
  const known = new Map();

  function keyOf(path) {
    const value = path.trim();
    if (!value) {
      return "";
    }
    const drive = /^([a-zA-Z]):[\\/]/.exec(value);
    if (drive) {
      return `${drive[1].toUpperCase()}:\\`;
    }
    if (LOCAL.test(value)) {
      return value;
    }
    const colon = value.indexOf(":");
    return colon > 0 ? value.slice(0, colon + 1) : "";
  }

  function load(path, key, force) {
    const current = known.get(key);
    if (current && (current.pending || (!force && Date.now() - current.at < MAX_AGE_MS))) {
      return current.pending || Promise.resolve(current.usage);
    }
    const pending = window.rcloneGui
      .pathUsage(nextId("path-usage"), path)
      .catch(() => null)
      .then((usage) => {
        known.set(key, { usage, at: Date.now() });
        return usage;
      });
    known.set(key, { ...current, pending });
    return pending;
  }

  class Meter {
    constructor(input, root) {
      this.input = input;
      this.root = root;
      this.bar = root.querySelector(".path-meter-bar");
      this.track = root.querySelector(".path-meter-track");
      this.text = root.querySelector(".path-meter-text");
      this.timer = null;
      this.token = 0;
      input.addEventListener("input", () => this.schedule());
      input.addEventListener("change", () => this.update());
    }

    schedule() {
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.update(), INPUT_DELAY_MS);
    }

    async update({ force = false } = {}) {
      clearTimeout(this.timer);
      const path = this.input.value;
      const key = keyOf(path);
      const token = ++this.token;
      if (!key || !window.rcloneGui) {
        this.render(null);
        return;
      }
      const usage = await load(path, key, force);
      if (token === this.token) {
        this.render(usage);
      }
    }

    render(usage) {
      const { total, used, free, supported } = usage || {};
      const taken = used ?? (Number.isFinite(total) && Number.isFinite(free) ? total - free : null);
      const visible = Boolean(supported) && (Number.isFinite(free) || Number.isFinite(taken));
      this.root.classList.toggle("hidden", !visible);
      if (!visible) {
        return;
      }
      const share = total > 0 && Number.isFinite(taken) ? Math.min(1, taken / total) : null;
      const left = free ?? (Number.isFinite(total) && Number.isFinite(taken) ? total - taken : null);
      this.text.textContent =
        share === null
          ? `${formatBytes(taken ?? 0)} used`
          : `${formatBytes(left)} free of ${formatBytes(total)}`;
      this.root.title = share === null ? "No size limit reported" : `${Math.round(share * 100)}% used`;
      this.track.classList.toggle("hidden", share === null);
      this.bar.style.width = `${Math.max(2, (share ?? 0) * 100)}%`;
      this.root.classList.toggle("is-warning", share >= 0.75 && share < 0.9);
      this.root.classList.toggle("is-full", share >= 0.9);
    }
  }

  const meters = [
    new Meter(document.getElementById("source"), document.getElementById("source-meter")),
    new Meter(document.getElementById("destination"), document.getElementById("destination-meter")),
  ];

  window.JobMeters = {
    update: () => meters.forEach((meter) => void meter.update()),
    refresh: () => {
      known.clear();
      meters.forEach((meter) => void meter.update({ force: true }));
    },
  };
})();
