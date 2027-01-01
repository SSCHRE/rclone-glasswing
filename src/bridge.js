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
    listDir: (id, remote, path) => call("list_dir", { id, remote, path }),
    cancelScan: (id) => call("cancel_scan", { id }),
    searchRemote: (id, remote, path, query) => call("search_remote", { id, remote, path, query }),
    onSearchResults: (callback) => subscribe("search-results", callback),
    folderSize: (id, remote, path) => call("folder_size", { id, remote, path }),
    remoteUsage: (id, remote) => call("remote_usage", { id, remote }),
    pathUsage: (id, path) => call("path_usage", { id, path }),
    previewJobCommand: (job) => call("preview_job_command", { job }),
    approveJobCommand: (job) => call("approve_job_command", { job }),
    getBwlimit: () => call("get_bwlimit"),
    setBwlimit: (value) => call("set_bwlimit", { value }),
    getWebhooks: () => call("get_webhooks"),
    setWebhooks: (value) => call("set_webhooks", { value }),
    testWebhook: (event, url, format) => call("test_webhook", { event, url, format }),
    scanSpace: (id, remote, path) => call("scan_space", { id, remote, path }),
    spaceLevel: (id, path) => call("space_level", { id, path }),
    releaseSpace: (id) => call("release_space", { id }),
    onSpaceProgress: (callback) => subscribe("space-progress", callback),
    compareFolders: (request) => call("compare_folders", request),
    onCompareProgress: (callback) => subscribe("compare-progress", callback),
    createFolder: (remote, path, name) => call("create_folder", { remote, path, name }),
    openCopy: (remote, path, size, modTime) => call("open_copy", { remote, path, size: size ?? null, modTime }),
    onOpenedCopyChanged: (callback) => subscribe("opened-copy-changed", callback),
    startTransfer: (request) => call("start_transfer", { request }),
    cancelTransfer: (kind) => call("cancel_transfer", { kind }),
    localItems: (paths) => call("local_items", { paths }),
    deleteEntries: (remote, path, items) => call("delete_entries", { remote, path, items }),
    renameEntry: (remote, path, name, newName) => call("rename_entry", { remote, path, name, newName }),
    previewFile: (id, remote, path, size) => call("preview_file", { id, remote, path, size: size ?? null }),
    previewArchive: (id, remote, path, size) => call("preview_archive", { id, remote, path, size: size ?? null }),
    previewStream: (id, remote, path) => call("preview_stream", { id, remote, path }),
    closePreview: (id) => call("close_preview", { id }),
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
    inspectVaultTarget: (target) => call("inspect_vault_target", { target }),
    createVault: (request) => call("create_vault", { request }),
    authorizeProvider: (provider) => call("authorize_provider", { provider }),
    reconnectRemote: (name) => call("reconnect_remote", { name }),
    openRcloneConfig: () => call("open_rclone_config"),
    getSignInCheck: () => call("get_sign_in_check"),
    setSignInCheck: (enabled) => call("set_sign_in_check", { enabled }),
    listSignIns: () => call("list_sign_ins"),
    checkSignIn: (remote) => call("check_sign_in", { remote }),
    getDrives: () => call("get_drives"),
    mountRemote: (request) => call("mount_remote", { request }),
    unmountRemote: (remote, force) => call("unmount_remote", { remote, force }),
    openWinfspPage: () => call("open_winfsp_page"),
    onDrivesChanged: (callback) => subscribe("drives-changed", callback),
    getShares: () => call("get_shares"),
    startShare: (request) => call("start_share", { request }),
    stopShare: (port, force) => call("stop_share", { port, force }),
    openShare: (port) => call("open_share", { port }),
    onSharesChanged: (callback) => subscribe("shares-changed", callback),
    listSavedJobs: () => call("list_saved_jobs"),
    saveJob: (job, name) => call("save_job", { job, name: name || null }),
    updateSavedJob: (id, job) => call("update_saved_job", { id, job }),
    renameSavedJob: (id, name) => call("rename_saved_job", { id, name }),
    deleteSavedJob: (id) => call("delete_saved_job", { id }),
    setJobSchedule: (id, schedule) => call("set_job_schedule", { id, schedule }),
    previewJobSchedule: (schedule) => call("preview_job_schedule", { schedule }),
    getScheduleSettings: () => call("get_schedule_settings"),
    setScheduleSettings: (changes) => call("set_schedule_settings", { changes }),
    getActiveJob: () => call("get_active_job"),
    onSchedulesChanged: (callback) => subscribe("schedules-changed", callback),
    listMigrations: () => call("list_migrations"),
    scanMigration: (route) => call("scan_migration", { route }),
    cancelMigrationTask: () => call("cancel_migration_task"),
    createMigration: (input) => call("create_migration", { input }),
    runMigrationNow: (id) => call("run_migration_now", { id }),
    verifyMigration: (id) => call("verify_migration", { id }),
    markMigrationSeen: (id) => call("mark_migration_seen", { id }),
    cleanupMigration: (id) => call("cleanup_migration", { id }),
    removeMigration: (id) => call("remove_migration", { id }),
    onMigrationsChanged: (callback) => subscribe("migrations-changed", callback),
    onMigrationProgress: (callback) => subscribe("migration-progress", callback),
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
    isRcloneMissing: () => call("is_rclone_missing"),
    installRclone: (addToPath) => call("install_rclone", { addToPath }),
    cancelRcloneInstall: () => call("cancel_rclone_install"),
    openRclonePage: () => call("open_rclone_page"),
    onRcloneInstallProgress: (callback) => subscribe("rclone-install-progress", callback),
    onAppUpdateProgress: (callback) => subscribe("app-update-progress", callback),
    minimizeWindow: () => appWindow.minimize(),
    toggleMaximizeWindow: () => appWindow.toggleMaximize(),
    getCustomTitlebar: () => call("get_custom_titlebar"),
    setCustomTitlebar: (enabled) => call("set_custom_titlebar", { enabled }),
    getExplorerMenu: () => call("get_explorer_menu"),
    setExplorerMenu: (enabled) => call("set_explorer_menu", { enabled }),
    dismissExplorerOffer: () => call("dismiss_explorer_offer"),
    takeExplorerUploads: () => call("take_explorer_uploads"),
    onExplorerUploads: (callback) => subscribe("explorer-uploads", callback),
    setWindowTheme: (theme) => appWindow.setTheme(theme),
    closeWindow: () => appWindow.close(),
    setZoom: (factor) => appWebview.setZoom(factor),
    onJobStarted: (callback) => subscribe("job-started", callback),
    onJobOutput: (callback) => subscribe("job-output", callback),
    onJobFinished: (callback) => subscribe("job-finished", callback),
    onSavedJobsChanged: (callback) => subscribe("saved-jobs-changed", callback),
    onHistoryChanged: (callback) => subscribe("history-changed", callback),
  };
})();
