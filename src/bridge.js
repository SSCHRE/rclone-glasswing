(() => {
  const tauri = window.__TAURI__;
  if (!tauri) {
    return;
  }

  const { invoke } = tauri.core;
  const { listen } = tauri.event;
  const appWindow = tauri.window.getCurrentWindow();
  const appWebview = tauri.webview.getCurrentWebview();

  const call = (command, args) =>
    invoke(command, args).catch((error) => {
      throw error instanceof Error ? error : new Error(String(error));
    });

  let startPending = false;
  const heldEvents = [];

  const subscribe = (channel, callback) => {
    const handler = (payload) => callback(payload);
    const unlisten = listen(channel, ({ payload }) => {
      if (startPending) {
        heldEvents.push(() => handler(payload));
      } else {
        handler(payload);
      }
    });
    return () => {
      unlisten.then((stop) => stop());
    };
  };

  const releaseHeldEvents = () => {
    setTimeout(() => {
      startPending = false;
      for (const deliver of heldEvents.splice(0)) {
        deliver();
      }
    }, 0);
  };

  window.rcloneGui = {
    getAppVersion: () => call("get_app_version"),
    getRcloneVersion: () => call("get_rclone_version"),
    listRemotes: () => call("list_remotes"),
    pickFolder: () => call("pick_folder"),
    pickFiles: () => call("pick_files"),
    listDir: (remote, path) => call("list_dir", { remote, path }),
    startTransfer: (request) => call("start_transfer", { request }),
    cancelTransfer: (kind) => call("cancel_transfer", { kind }),
    localItems: (paths) => call("local_items", { paths }),
    deleteEntries: (remote, path, items) => call("delete_entries", { remote, path, items }),
    renameEntry: (remote, path, name, newName) => call("rename_entry", { remote, path, name, newName }),
    showInFolder: (path) => call("show_in_folder", { path }),
    onTransferProgress: (callback) => subscribe("transfer-progress", callback),
    onTransferFinished: (callback) => subscribe("transfer-finished", callback),
    onFileDrop: (callback) => {
      const unlisten = appWebview.onDragDropEvent((event) => callback(event.payload));
      return () => {
        unlisten.then((stop) => stop());
      };
    },
    startJob: async (job) => {
      startPending = true;
      try {
        return await call("start_job", { job });
      } finally {
        releaseHeldEvents();
      }
    },
    stopJob: () => call("stop_job"),
    getConfigPath: () => call("get_config_path"),
    listRemoteEntries: () => call("list_remote_entries"),
    getConfigProviders: () => call("get_config_providers"),
    getRemoteRedacted: (name) => call("get_remote_redacted", { name }),
    createRemote: (request) => call("create_remote", { request }),
    deleteRemote: (name) => call("delete_remote", { name }),
    authorizeProvider: (provider) => call("authorize_provider", { provider }),
    reconnectRemote: (name) => call("reconnect_remote", { name }),
    openRcloneConfig: () => call("open_rclone_config"),
    listSavedJobs: () => call("list_saved_jobs"),
    saveJob: (job, name) => call("save_job", { job, name: name || null }),
    updateSavedJob: (id, job) => call("update_saved_job", { id, job }),
    renameSavedJob: (id, name) => call("rename_saved_job", { id, name }),
    deleteSavedJob: (id) => call("delete_saved_job", { id }),
    listRuns: () => call("list_runs"),
    getRunLog: (id) => call("get_run_log", { id }),
    deleteRun: (id) => call("delete_run", { id }),
    clearRuns: () => call("clear_runs"),
    checkAppUpdate: () => call("check_app_update"),
    downloadAppUpdate: () => call("download_app_update"),
    installAppUpdate: () => call("install_app_update"),
    openReleasePage: (version) => call("open_release_page", { version }),
    checkRcloneUpdate: () => call("check_rclone_update"),
    updateRclone: () => call("update_rclone"),
    onAppUpdateProgress: (callback) => subscribe("app-update-progress", callback),
    minimizeWindow: () => appWindow.minimize(),
    toggleMaximizeWindow: () => appWindow.toggleMaximize(),
    closeWindow: () => appWindow.close(),
    setZoom: (factor) => appWebview.setZoom(factor),
    onJobStarted: (callback) => subscribe("job-started", callback),
    onJobOutput: (callback) => subscribe("job-output", callback),
    onJobFinished: (callback) => subscribe("job-finished", callback),
    onSavedJobsChanged: (callback) => subscribe("saved-jobs-changed", callback),
    onHistoryChanged: (callback) => subscribe("history-changed", callback),
  };
})();
