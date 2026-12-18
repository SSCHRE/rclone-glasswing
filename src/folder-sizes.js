(() => {
  const { baseOf, formatBytes, isInside, location, nextId, plural } = window.BrowseKit;
  const STORE_KEY = "glasswing.folderSizes.v1";
  const MAX_KEPT = 5000;
  const MAX_AGE_MS = 30 * 24 * 60 * 60 * 1000;
  const SAVE_DELAY_MS = 800;
  const CONCURRENCY = 2;

  const sizes = new Map();
  const jobs = new Map();
  const queue = [];
  const listeners = new Set();
  let running = 0;
  let saveTimer = null;

  try {
    const oldest = Date.now() - MAX_AGE_MS;
    const saved = JSON.parse(localStorage.getItem(STORE_KEY) || "[]");
    for (const [key, size] of Array.isArray(saved) ? saved : []) {
      if (typeof key === "string" && Number.isFinite(size?.bytes) && Number.isFinite(size?.count) && size.at > oldest) {
        sizes.set(key, { bytes: size.bytes, count: size.count, at: size.at });
      }
    }
  } catch {}

  function save() {
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      const newest = [...sizes].sort((left, right) => right[1].at - left[1].at).slice(0, MAX_KEPT);
      try {
        localStorage.setItem(STORE_KEY, JSON.stringify(newest));
      } catch {}
    }, SAVE_DELAY_MS);
  }

  function changed() {
    for (const listener of listeners) {
      listener();
    }
  }

  async function run(key, job) {
    job.id = nextId("size");
    running += 1;
    try {
      const size = await window.rcloneGui.folderSize(job.id, job.remote, job.path);
      if (size && !job.stale) {
        sizes.set(key, { ...size, at: Date.now() });
        save();
        if (job.announce) {
          window.Toast.show({
            key: `size-${key}`,
            title: `${baseOf(job.path) || key} is ${formatBytes(size.bytes)}`,
            text: `${plural(size.count, "file")} in total.`,
          });
        }
      }
    } catch (error) {
      window.Toast.show({
        key: `size-${key}`,
        title: `Couldn't measure ${baseOf(job.path) || key}`,
        text: error.message,
        tone: "error",
      });
    }
    running -= 1;
    jobs.delete(key);
    changed();
    pump();
  }

  function pump() {
    while (running < CONCURRENCY && queue.length) {
      const key = queue.shift();
      const job = jobs.get(key);
      if (job) {
        void run(key, job);
      }
    }
  }

  function measure(remote, paths, { announce = false } = {}) {
    for (const path of paths) {
      const key = location(remote, path);
      if (jobs.has(key)) {
        continue;
      }
      jobs.set(key, { remote, path, announce, id: "", stale: false });
      queue.push(key);
    }
    changed();
    pump();
  }

  function cancel(remote, path) {
    const key = location(remote, path);
    const job = jobs.get(key);
    if (!job) {
      return;
    }
    if (job.id) {
      job.stale = true;
      window.rcloneGui.cancelScan(job.id).catch(() => {});
      return;
    }
    jobs.delete(key);
    queue.splice(queue.indexOf(key), 1);
    changed();
  }

  function drop(remote, path) {
    const affected = (key) => {
      const colon = key.indexOf(":");
      const other = key.slice(colon + 1);
      return key.slice(0, colon) === remote && (isInside(path, other) || isInside(other, path));
    };
    for (const key of [...sizes.keys()].filter(affected)) {
      sizes.delete(key);
    }
    for (const [key, job] of jobs) {
      if (affected(key)) {
        job.stale = true;
      }
    }
    save();
    changed();
  }

  function add(remote, items) {
    for (const item of items) {
      sizes.set(location(remote, item.path), { bytes: item.bytes, count: item.count, at: Date.now() });
    }
    save();
    changed();
  }

  window.FolderSizes = {
    add,
    cancel,
    drop,
    measure,
    get: (remote, path) => sizes.get(location(remote, path)),
    isMeasuring: (remote, path) => jobs.has(location(remote, path)),
    onChange: (listener) => listeners.add(listener),
  };
})();
