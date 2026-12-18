(() => {
  const RATE_WINDOW_MS = 10000;
  const SUCCESS_HIDE_MS = 4000;

  const LABELS = {
    upload: { active: "Uploading", noun: "Upload", past: "uploaded", arrow: "M12 19V5M6 11l6-6 6 6" },
    download: { active: "Downloading", noun: "Download", past: "downloaded", arrow: "M12 5v14M6 13l6 6 6-6" },
    copy: { active: "Copying", noun: "Copy", past: "copied", arrow: "M5 12h14M13 6l6 6-6 6" },
    move: { active: "Moving", noun: "Move", past: "moved", arrow: "M5 12h14M13 6l6 6-6 6" },
    open: { active: "Getting a copy", noun: "Download", past: "downloaded", arrow: "M12 5v14M6 13l6 6 6-6" },
  };

  const TEMPLATE = `
    <span class="transfer-panel-icon" aria-hidden="true">
      <svg viewBox="0 0 24 24">
        <path class="transfer-icon-arrow" />
        <path class="transfer-icon-check" pathLength="1" d="M5 12.5l4.5 4.5L19 7.5" />
        <path class="transfer-icon-alert" d="M12 7v6M12 17h.01" />
      </svg>
    </span>
    <span class="transfer-panel-title"></span>
    <span class="transfer-panel-file"></span>
    <span class="transfer-panel-summary"></span>
    <div class="transfer-panel-track" role="progressbar" aria-valuemin="0" aria-valuemax="100">
      <div class="transfer-panel-bar"></div>
    </div>
    <span class="transfer-panel-percent"></span>
    <span class="transfer-panel-meta"></span>
    <div class="transfer-panel-controls">
      <button type="button" class="transfer-panel-open hidden" aria-label="Open folder" title="Open folder">
        <svg class="icon icon-sm" aria-hidden="true"><use href="#i-folder" /></svg>
      </button>
      <button type="button" class="transfer-panel-minimize">
        <svg class="icon icon-sm" aria-hidden="true"><use href="#i-chevron-right" /></svg>
      </button>
      <button type="button" class="transfer-panel-action">
        <svg class="icon icon-sm" aria-hidden="true"><use href="#i-win-close" /></svg>
      </button>
    </div>`;

  let minimizedPreference = false;

  function formatDuration(seconds) {
    const total = Math.max(0, Math.round(seconds));
    if (total < 60) {
      return `${total}s`;
    }
    if (total < 3600) {
      return `${Math.floor(total / 60)}m ${total % 60}s`;
    }
    return `${Math.floor(total / 3600)}h ${Math.floor((total % 3600) / 60)}m`;
  }

  function itemsLabel(count) {
    return `${count} item${count === 1 ? "" : "s"}`;
  }

  class TransferPanel {
    constructor(container, kind, { formatBytes, onBatchFinished, onIdle }) {
      this.kind = kind;
      this.labels = LABELS[kind];
      this.formatBytes = formatBytes;
      this.onBatchFinished = onBatchFinished;
      this.onIdle = onIdle;
      this.queue = [];
      this.running = false;
      this.cancelling = false;
      this.hideTimer = null;
      this.resolveBatch = null;
      this.resetState();
      this.build(container);

      window.rcloneGui?.onTransferProgress((progress) => {
        if (progress.kind === kind) {
          this.handleProgress(progress);
        }
      });
      window.rcloneGui?.onTransferFinished((result) => {
        if (result.kind === kind) {
          this.resolveBatch?.(result);
        }
      });
    }

    build(container) {
      this.panel = document.createElement("section");
      this.panel.className = "transfer-panel hidden";
      this.panel.dataset.kind = this.kind;
      this.panel.setAttribute("aria-label", this.labels.noun);
      this.panel.innerHTML = TEMPLATE;
      const part = (name) => this.panel.querySelector(`.transfer-panel-${name}`);
      this.title = part("title");
      this.title.setAttribute("role", "status");
      this.file = part("file");
      this.summary = part("summary");
      this.track = part("track");
      this.bar = part("bar");
      this.percent = part("percent");
      this.meta = part("meta");
      this.openButton = part("open");
      this.minimizeButton = part("minimize");
      this.action = part("action");
      this.panel.querySelector(".transfer-icon-arrow").setAttribute("d", this.labels.arrow);
      this.track.setAttribute("aria-label", `${this.labels.noun} progress`);

      this.action.addEventListener("click", () => this.handleAction());
      this.minimizeButton.addEventListener("click", () => this.setMinimized(!this.minimized, true));
      this.openButton.addEventListener("click", () => {
        window.rcloneGui.showInFolder(this.localDir).catch(() => {});
      });
      this.panel.addEventListener("click", (event) => {
        if (this.minimized && !event.target.closest("button")) {
          this.setMinimized(false, true);
        }
      });
      this.panel.addEventListener("mouseenter", () => clearTimeout(this.hideTimer));
      this.panel.addEventListener("mouseleave", () => {
        if (!this.running && this.panel.classList.contains("is-success")) {
          this.scheduleHide();
        }
      });

      this.setMinimized(minimizedPreference);
      container.append(this.panel);
    }

    resetState() {
      Object.assign(this, {
        items: [],
        offset: 0,
        itemIndex: 0,
        itemBytes: 0,
        currentFile: "",
        completed: 0,
        failed: 0,
        errors: [],
        rateSamples: [],
        rate: 0,
      });
    }

    enqueue(batch) {
      if (!this.running) {
        this.resetState();
        this.localDir = "";
        this.setMinimized(minimizedPreference);
      }
      this.items.push(...batch.items);
      this.queue.push(batch);
      if (this.running) {
        this.renderProgress();
      } else {
        void this.run();
      }
    }

    async run() {
      this.running = true;
      this.cancelling = false;
      let cancelled = false;
      while (this.queue.length && !this.cancelling) {
        const batch = this.queue.shift();
        this.beginItem(0);
        this.renderProgress();
        const result = await this.runBatch(batch);
        this.completed += result.completed;
        this.failed += result.failed;
        this.errors.push(...result.errors);
        this.localDir = result.localDir || this.localDir;
        cancelled = cancelled || result.status === "cancelled";
        if (!cancelled) {
          this.offset += batch.items.length;
        }
        this.onBatchFinished?.(result, batch);
      }
      cancelled = cancelled || this.queue.length > 0;
      this.queue.length = 0;
      this.running = false;
      this.cancelling = false;
      this.renderResult(cancelled);
      this.onIdle?.();
    }

    async runBatch(batch) {
      const finished = new Promise((resolve) => {
        this.resolveBatch = resolve;
      });
      try {
        if (batch.request) {
          await window.rcloneGui.startTransfer(batch.request);
          if (this.cancelling) {
            void this.requestCancel();
          }
        }
        return await finished;
      } catch (error) {
        return {
          ...batch.request,
          status: "failed",
          completed: 0,
          failed: batch.items.length,
          errors: [error.message || `${this.labels.noun} didn't start.`],
        };
      } finally {
        this.resolveBatch = null;
      }
    }

    requestCancel() {
      return window.rcloneGui.cancelTransfer(this.kind).catch(() => {});
    }

    handleAction() {
      if (!this.running) {
        this.hide();
        return;
      }
      this.cancelling = true;
      this.renderProgress();
      void this.requestCancel();
    }

    beginItem(index) {
      this.itemIndex = index;
      this.itemBytes = 0;
      this.currentFile = "";
    }

    handleProgress(progress) {
      if (!this.running) {
        this.enqueue({
          items: Array.from({ length: progress.count }, () => ({ name: progress.name, isDir: false, size: null })),
        });
      }
      if (progress.index !== this.itemIndex) {
        const previous = this.items[this.offset + this.itemIndex];
        if (previous && previous.size === null) {
          previous.size = this.itemBytes;
          previous.measured = true;
        }
        this.beginItem(progress.index);
      }
      const item = this.items[this.offset + progress.index];
      if (!item) {
        return;
      }
      item.name = progress.name;
      if (progress.total > 0 && (item.size === null || item.measured)) {
        item.size = progress.total;
        item.measured = true;
      }
      const bytes = item.size ? Math.min(progress.bytes, item.size) : progress.bytes;
      this.itemBytes = Math.max(this.itemBytes, bytes);
      this.currentFile = item.isDir ? progress.current : "";
      this.recordRate();
      this.renderProgress();
    }

    doneBytes() {
      const before = this.items.slice(0, this.offset + this.itemIndex);
      return before.reduce((sum, item) => sum + (item.size || 0), 0) + this.itemBytes;
    }

    totalBytes() {
      return this.items.reduce((sum, item) => sum + (item.size || 0), 0);
    }

    recordRate() {
      const now = performance.now();
      const samples = this.rateSamples;
      samples.push({ time: now, bytes: this.doneBytes() });
      while (samples.length > 2 && now - samples[1].time > RATE_WINDOW_MS) {
        samples.shift();
      }
      const elapsed = (now - samples[0].time) / 1000;
      if (elapsed >= 1) {
        this.rate = Math.max(0, (samples.at(-1).bytes - samples[0].bytes) / elapsed);
      }
    }

    fraction() {
      const total = this.totalBytes();
      if (total > 0 && this.items.every((item) => item.size !== null && (!item.measured || this.items.length === 1))) {
        return Math.min(1, this.doneBytes() / total);
      }
      const size = this.items[this.offset + this.itemIndex]?.size;
      const current = size ? Math.min(1, this.itemBytes / size) : 0;
      return this.items.length ? Math.min(1, (this.offset + this.itemIndex + current) / this.items.length) : 0;
    }

    setBar(fraction) {
      this.bar.style.width = `${fraction * 100}%`;
      this.track.setAttribute("aria-valuenow", String(Math.floor(fraction * 100)));
    }

    setText(element, text, title = text) {
      if (element.textContent !== text) {
        element.textContent = text;
      }
      element.title = title;
    }

    renderProgress() {
      const count = this.items.length;
      const position = Math.min(this.offset + this.itemIndex + 1, count);
      const item = this.items[position - 1];
      const fraction = this.fraction();
      const percent = `${Math.floor(fraction * 100)}%`;

      this.show();
      if (this.cancelling) {
        this.setText(this.title, "Cancelling…");
        this.setText(this.summary, "Cancelling…");
      } else {
        this.setText(this.title, count > 1 ? `${this.labels.active} ${position} of ${count}` : this.labels.active);
        this.setText(this.summary, count > 1 ? `${position} of ${count} · ${percent}` : percent);
      }
      this.percent.textContent = percent;
      this.setText(this.file, this.currentFile ? `${item.name}/${this.currentFile}` : item?.name || "");
      this.setBar(fraction);
      this.meta.textContent = this.metaText(item);
      this.openButton.classList.add("hidden");
      this.setActionLabel("Cancel");
      this.action.disabled = this.cancelling;
    }

    metaText(item) {
      const total = this.totalBytes();
      if (total <= 0 || !item) {
        return "Starting…";
      }
      const done = this.doneBytes();
      const amount = `${this.formatBytes(done)} of ${this.formatBytes(total)}`;
      if (item.size > 0 && this.itemBytes >= item.size) {
        return `${amount} · Finishing up…`;
      }
      if (this.rate <= 0) {
        return amount;
      }
      const speed = `${amount} · ${this.formatBytes(this.rate)}/s`;
      const known = this.items.every((other) => other.size !== null);
      return known ? `${speed} · ${formatDuration((total - done) / this.rate)} left` : speed;
    }

    renderResult(cancelled) {
      const { noun, past } = this.labels;
      const count = this.items.length;
      const failed = this.failed > 0;
      const success = !cancelled && !failed;
      const doneText = count === 1 && this.completed === 1 ? this.items[0].name : `${itemsLabel(this.completed)} ${past}`;

      this.show(success ? "is-success" : "is-error");
      if (cancelled) {
        this.setText(this.title, `${noun} cancelled`);
        this.setText(this.summary, "Cancelled");
      } else if (failed) {
        this.setText(this.title, this.failed === count ? `${noun} failed` : `${noun} finished with errors`);
        this.setText(this.summary, "Failed");
      } else {
        this.setText(this.title, `${noun} complete`);
        this.setText(this.summary, "Done");
      }
      this.percent.textContent = "";
      if (failed) {
        this.setText(this.file, this.errors[0] || "", this.errors.join("\n"));
      } else if (cancelled) {
        this.setText(this.file, this.items[this.offset + this.itemIndex]?.name || doneText);
      } else {
        this.setText(this.file, doneText);
      }
      if (success) {
        this.setBar(1);
        this.meta.textContent = this.formatBytes(this.totalBytes());
      } else {
        this.meta.textContent = `${this.completed} of ${count} ${past}${failed ? ` · ${this.failed} failed` : ""}`;
      }
      this.openButton.classList.toggle("hidden", !this.localDir || !this.completed);
      this.setActionLabel("Dismiss");
      this.action.disabled = false;
      if (success && !this.panel.matches(":hover")) {
        this.scheduleHide();
      }
    }

    setMinimized(minimized, remember = false) {
      this.minimized = minimized;
      if (remember) {
        minimizedPreference = minimized;
      }
      this.panel.classList.toggle("is-minimized", minimized);
      const label = minimized ? "Expand" : "Minimize";
      this.minimizeButton.setAttribute("aria-label", label);
      this.minimizeButton.setAttribute("aria-expanded", String(!minimized));
      this.minimizeButton.title = label;
    }

    setActionLabel(label) {
      this.action.setAttribute("aria-label", label);
      this.action.title = label;
    }

    show(variant = "") {
      clearTimeout(this.hideTimer);
      this.panel.classList.remove("hidden");
      this.panel.classList.toggle("is-success", variant === "is-success");
      this.panel.classList.toggle("is-error", variant === "is-error");
    }

    scheduleHide() {
      clearTimeout(this.hideTimer);
      this.hideTimer = setTimeout(() => this.hide(), SUCCESS_HIDE_MS);
    }

    hide() {
      clearTimeout(this.hideTimer);
      this.panel.classList.add("hidden");
    }
  }

  window.TransferPanel = TransferPanel;
})();
