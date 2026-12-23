(() => {
  const UNITS = { K: "KB/s", M: "MB/s" };
  const RATE = /^(\d+(?:\.\d+)?)([KMG])$/;
  const SCHEDULE = /^(\d{2}:\d{2}),(\d+(?:\.\d+)?[KMG]) (\d{2}:\d{2}),off$/;
  const CUSTOM = "custom";
  const $ = (id) => document.getElementById(id);

  const ui = {
    button: $("speed-limit"),
    label: $("speed-limit-label"),
    dialog: $("limit-dialog"),
    form: $("limit-form"),
    presets: [...document.querySelectorAll("#limit-presets input")],
    custom: $("limit-custom"),
    amount: $("limit-amount"),
    unit: $("limit-unit"),
    scheduled: $("limit-scheduled"),
    hours: $("limit-hours"),
    from: $("limit-from"),
    to: $("limit-to"),
    timeline: $("limit-timeline"),
    hint: $("limit-hint"),
    remove: $("limit-remove"),
    cancel: $("limit-cancel"),
    save: $("limit-save"),
  };

  let limit = "";
  let busy = false;

  function parse(value) {
    const schedule = SCHEDULE.exec(value);
    const rate = RATE.exec(schedule ? schedule[2] : value);
    if (!rate) {
      return null;
    }
    const [, amount, unit] = rate;
    return {
      amount: unit === "G" ? String(Number(amount) * 1024) : amount,
      unit: unit === "G" ? "M" : unit,
      from: schedule?.[1] || "",
      to: schedule?.[3] || "",
    };
  }

  function describe(value) {
    const parsed = parse(value);
    if (!parsed) {
      return value || "Full speed";
    }
    const rate = `${parsed.amount} ${UNITS[parsed.unit]}`;
    return parsed.from ? `${rate}, ${parsed.from}–${parsed.to}` : rate;
  }

  function renderButton() {
    ui.label.textContent = describe(limit);
    ui.button.classList.toggle("is-limited", Boolean(limit));
    ui.button.title = limit ? `Speed limited to ${describe(limit)}. Click to change.` : "Set a speed limit";
  }

  function selectedPreset() {
    return ui.presets.find((input) => input.checked)?.value ?? "";
  }

  function readRate() {
    const preset = selectedPreset();
    if (preset !== CUSTOM) {
      return preset;
    }
    const amount = Number(Number(ui.amount.value).toFixed(3));
    return amount > 0 && amount < 1e6 ? `${amount}${ui.unit.value}` : "";
  }

  function minutesOf(time) {
    const [hours, minutes] = time.split(":").map(Number);
    return hours * 60 + minutes;
  }

  function readForm() {
    const rate = readRate();
    const { value: from } = ui.from;
    const { value: to } = ui.to;
    if (!rate) {
      const custom = selectedPreset() === CUSTOM;
      return {
        value: "",
        valid: !custom,
        state: custom ? "warn" : "off",
        text: custom ? "Enter a speed, or pick Unlimited." : "No limit, everything runs at full speed.",
      };
    }
    if (!ui.scheduled.checked) {
      return { value: rate, valid: true, state: "limited", text: "Limited all day." };
    }
    if (!from || !to || from === to) {
      return { value: "", valid: false, state: "warn", text: "Pick two different times, or turn off the hours to limit all day." };
    }
    return {
      value: `${from},${rate} ${to},off`,
      valid: true,
      state: "limited",
      text: `Limited from ${from} to ${to}, full speed the rest of the day.`,
    };
  }

  function setHint(state, text) {
    ui.hint.dataset.state = state;
    ui.hint.textContent = text;
  }

  function renderTimeline() {
    const { value: from } = ui.from;
    const { value: to } = ui.to;
    const known = Boolean(from && to && from !== to);
    ui.timeline.classList.toggle("is-empty", !known);
    ui.timeline.classList.toggle("is-overnight", known && from > to);
    if (known) {
      ui.timeline.style.setProperty("--from", `${minutesOf(from) / 14.4}%`);
      ui.timeline.style.setProperty("--to", `${minutesOf(to) / 14.4}%`);
    }
  }

  function renderForm() {
    const preset = selectedPreset();
    const form = readForm();
    ui.custom.classList.toggle("hidden", preset !== CUSTOM);
    ui.scheduled.disabled = !preset;
    ui.hours.classList.toggle("hidden", !preset || !ui.scheduled.checked);
    renderTimeline();
    setHint(form.state, form.text);
    ui.save.disabled = busy || !form.valid;
    ui.remove.disabled = busy;
  }

  function focusPreset() {
    if (selectedPreset() === CUSTOM) {
      ui.amount.focus();
      ui.amount.select();
    } else {
      ui.presets.find((input) => input.checked)?.focus();
    }
  }

  function open() {
    const parsed = parse(limit);
    const rate = parsed ? `${parsed.amount}${parsed.unit}` : "";
    const known = ui.presets.some((input) => input.value === rate);
    for (const input of ui.presets) {
      input.checked = input.value === (known ? rate : CUSTOM);
    }
    ui.amount.value = parsed?.amount || "";
    ui.unit.value = parsed?.unit || "M";
    ui.scheduled.checked = Boolean(parsed?.from);
    ui.from.value = parsed?.from || "08:00";
    ui.to.value = parsed?.to || "18:00";
    ui.remove.classList.toggle("hidden", !limit);
    renderForm();
    ui.dialog.classList.remove("hidden");
    ui.dialog.setAttribute("aria-hidden", "false");
    focusPreset();
  }

  function close() {
    if (busy) {
      return;
    }
    ui.dialog.classList.add("hidden");
    ui.dialog.setAttribute("aria-hidden", "true");
    ui.button.focus({ preventScroll: true });
  }

  async function save(value) {
    if (busy) {
      return;
    }
    busy = true;
    renderForm();
    let failure = "";
    try {
      limit = await window.rcloneGui.setBwlimit(value);
      renderButton();
    } catch (error) {
      failure = error.message || "Couldn't save the limit.";
    }
    busy = false;
    renderForm();
    if (failure) {
      setHint("warn", failure);
    } else {
      close();
    }
  }

  for (const input of ui.presets) {
    input.addEventListener("change", () => {
      const rate = RATE.exec(input.value);
      if (rate) {
        [, ui.amount.value, ui.unit.value] = rate;
      }
      renderForm();
    });
    input.addEventListener("click", (event) => {
      if (input.value === CUSTOM && event.detail) {
        focusPreset();
      }
    });
  }
  for (const input of [ui.amount, ui.unit, ui.scheduled, ui.from, ui.to]) {
    input.addEventListener("input", renderForm);
  }
  ui.button.addEventListener("click", open);
  ui.cancel.addEventListener("click", close);
  $("limit-backdrop").addEventListener("click", close);
  ui.remove.addEventListener("click", () => void save(""));
  ui.form.addEventListener("submit", (event) => {
    event.preventDefault();
    const form = readForm();
    if (form.valid) {
      void save(form.value);
    }
  });
  ui.dialog.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      close();
    }
  });

  renderButton();
  window.rcloneGui
    ?.getBwlimit()
    .then((value) => {
      limit = value;
      renderButton();
    })
    .catch(() => {});
})();
