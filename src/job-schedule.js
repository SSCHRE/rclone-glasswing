(() => {
  const $ = (id) => document.getElementById(id);
  const WEEKDAYS = [1, 2, 3, 4, 5];

  const ui = {
    dialog: $("schedule-dialog"),
    form: $("schedule-form"),
    jobName: $("schedule-job-name"),
    types: [...document.querySelectorAll("#schedule-type input")],
    intervalRow: $("schedule-interval-row"),
    hours: $("schedule-hours"),
    daysRow: $("schedule-days-row"),
    days: [...document.querySelectorAll("#schedule-days-row input")],
    dayPresets: [...document.querySelectorAll("#schedule-days-row [data-schedule-days]")],
    timeRow: $("schedule-time-row"),
    time: $("schedule-time"),
    catchUpRow: $("schedule-catchup-row"),
    catchUp: $("schedule-catchup"),
    next: $("schedule-next"),
    commandWrap: $("schedule-command-wrap"),
    command: $("schedule-command"),
    runInBackground: $("schedule-run-in-background"),
    openAtLogin: $("schedule-open-at-login"),
    loginNote: $("schedule-login-note"),
    error: $("schedule-error"),
    cancel: $("schedule-cancel"),
    save: $("schedule-save"),
  };

  let current = null;
  let previewToken = 0;
  let saving = false;

  function formatNextRun(timestamp) {
    const date = new Date(timestamp);
    const today = new Date();
    const tomorrow = new Date();
    tomorrow.setDate(today.getDate() + 1);
    const time = date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
    if (date.toDateString() === today.toDateString()) {
      return `today at ${time}`;
    }
    if (date.toDateString() === tomorrow.toDateString()) {
      return `tomorrow at ${time}`;
    }
    return `${date.toLocaleDateString(undefined, { weekday: "long", day: "numeric", month: "short" })} at ${time}`;
  }

  function selectedType() {
    return ui.types.find((input) => input.checked)?.value || "off";
  }

  function selectedDays() {
    return ui.days.filter((input) => input.checked).map((input) => Number(input.value));
  }

  function readForm() {
    const type = selectedType();
    if (type === "off") {
      return { enabled: false };
    }
    return {
      enabled: true,
      type,
      everyHours: Number(ui.hours.value),
      time: ui.time.value,
      days: selectedDays(),
      catchUp: ui.catchUp.checked,
    };
  }

  function fillForm(schedule) {
    const type = schedule?.enabled ? schedule.type : "off";
    for (const input of ui.types) {
      input.checked = input.value === type;
    }
    ui.hours.value = String(schedule?.everyHours || 6);
    ui.time.value = schedule?.time || "02:00";
    const days = schedule?.days?.length ? schedule.days : WEEKDAYS;
    for (const input of ui.days) {
      input.checked = days.includes(Number(input.value));
    }
    ui.catchUp.checked = schedule?.catchUp !== false;
  }

  function dayKey(days) {
    return [...days].sort((a, b) => a - b).join(",");
  }

  function presetDays(button) {
    return button.dataset.scheduleDays.split(",").map(Number);
  }

  function updateDayPresets() {
    const chosen = dayKey(selectedDays());
    for (const button of ui.dayPresets) {
      button.classList.toggle("is-active", dayKey(presetDays(button)) === chosen);
    }
  }

  function renderNext(state, title, detail = "") {
    ui.next.dataset.state = state;
    const titleEl = document.createElement("span");
    titleEl.className = "schedule-next-title";
    titleEl.textContent = title;
    const nodes = [titleEl];
    if (detail) {
      const detailEl = document.createElement("span");
      detailEl.className = "schedule-next-detail";
      detailEl.textContent = detail;
      nodes.push(detailEl);
    }
    ui.next.replaceChildren(...nodes);
  }

  async function updateForm() {
    const type = selectedType();
    const enabled = type !== "off";
    ui.intervalRow.classList.toggle("hidden", type !== "interval");
    ui.daysRow.classList.toggle("hidden", type !== "weekly");
    ui.timeRow.classList.toggle("hidden", type !== "daily" && type !== "weekly");
    ui.catchUpRow.classList.toggle("hidden", !enabled);
    ui.commandWrap.classList.toggle("hidden", !enabled);
    ui.error.textContent = "";
    updateDayPresets();

    if (!enabled) {
      renderNext(
        "off",
        current?.job.schedule?.enabled
          ? "Saving turns this schedule off. The job stays in Saved jobs."
          : "This job only runs when you start it.",
      );
      ui.save.disabled = saving;
      return;
    }

    const token = ++previewToken;
    try {
      const preview = await window.rcloneGui.previewJobSchedule(readForm());
      if (token !== previewToken) {
        return;
      }
      renderNext("on", `Next run ${formatNextRun(preview.nextRunAt)}`, preview.description);
      ui.save.disabled = saving;
    } catch (error) {
      if (token !== previewToken) {
        return;
      }
      renderNext("error", error.message);
      ui.save.disabled = true;
    }
  }

  async function loadSettings() {
    const settings = await window.rcloneGui.getScheduleSettings();
    ui.runInBackground.checked = settings.runInBackground;
    ui.openAtLogin.checked = settings.openAtLogin;
    ui.openAtLogin.disabled = !settings.canOpenAtLogin;
    ui.loginNote.textContent = settings.canOpenAtLogin ? "(starts in the tray)" : "(only in the installed app)";
  }

  function commandFor(job) {
    return {
      operation: job.operation,
      source: job.source,
      destination: job.destination,
      dryRun: job.dryRun,
      deleteExcluded: job.deleteExcluded,
      resync: false,
      extraFlags: typeof parseFlags === "function" ? parseFlags(job.extraArgs || "") : [],
      extraArgs: job.extraArgs || "",
    };
  }

  async function open(job, { onSaved } = {}) {
    current = { job, onSaved };
    saving = false;
    ui.jobName.textContent = job.name;
    fillForm(job.schedule);
    ui.command.textContent = "";
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    (ui.types.find((input) => input.checked) || ui.types[0]).focus();
    void updateForm();
    void loadSettings().catch(() => {});
    try {
      const preview = await window.rcloneGui.previewJobCommand(commandFor(job));
      ui.command.textContent = preview.command;
    } catch (error) {
      ui.command.textContent = error.message;
    }
  }

  function close() {
    if (saving) {
      return;
    }
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
    current = null;
  }

  async function save() {
    if (!current || ui.save.disabled || saving) {
      return;
    }
    const { job, onSaved } = current;
    saving = true;
    ui.save.disabled = true;
    try {
      await window.rcloneGui.setScheduleSettings({
        runInBackground: ui.runInBackground.checked,
        openAtLogin: ui.openAtLogin.disabled ? undefined : ui.openAtLogin.checked,
      });
      const jobs = await window.rcloneGui.setJobSchedule(job.id, readForm());
      saving = false;
      close();
      onSaved?.(jobs.find((entry) => entry.id === job.id) || null, jobs);
    } catch (error) {
      saving = false;
      ui.error.textContent = error.message;
      ui.save.disabled = false;
    }
  }

  for (const input of [...ui.types, ui.hours, ui.time, ...ui.days]) {
    input.addEventListener("input", () => void updateForm());
    input.addEventListener("change", () => void updateForm());
  }
  for (const button of ui.dayPresets) {
    button.addEventListener("click", () => {
      const days = presetDays(button);
      for (const input of ui.days) {
        input.checked = days.includes(Number(input.value));
      }
      void updateForm();
    });
  }
  ui.cancel.addEventListener("click", close);
  $("schedule-backdrop").addEventListener("click", close);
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

  window.JobSchedule = { open, formatNextRun };
})();
