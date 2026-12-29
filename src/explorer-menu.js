(() => {
  const $ = (id) => document.getElementById(id);
  const OFFER_DELAY_MS = 1500;

  const ui = {
    row: $("explorer-menu-row"),
    toggle: $("explorer-menu"),
    offer: $("explorer-offer"),
    backdrop: $("explorer-offer-backdrop"),
    yes: $("explorer-offer-yes"),
    no: $("explorer-offer-no"),
  };

  function bridge() {
    return window.rcloneGui;
  }

  function render(menu) {
    ui.row.classList.toggle("hidden", !menu.supported);
    ui.toggle.checked = menu.enabled;
  }

  async function change(enabled) {
    ui.toggle.disabled = true;
    try {
      render(await bridge().setExplorerMenu(enabled));
      window.Toast.show(
        enabled
          ? {
              key: "explorer-menu",
              title: "Added to Explorer",
              text: "Right-click files or folders and pick Upload with Glasswing. On Windows 11 it's under Show more options.",
              duration: 9000,
            }
          : { key: "explorer-menu", title: "Removed from Explorer", text: "Upload with Glasswing is gone from the right-click menu." },
      );
    } catch (error) {
      ui.toggle.checked = !enabled;
      window.Toast.show({ key: "explorer-menu", title: "Couldn't change the Explorer menu", text: error.message, tone: "error" });
    }
    ui.toggle.disabled = false;
  }

  function isOffering() {
    return !ui.offer.classList.contains("hidden");
  }

  function closeOffer() {
    ui.offer.classList.add("hidden");
    ui.offer.setAttribute("aria-hidden", "true");
  }

  function openOffer() {
    if (document.querySelector("dialog[open], .popup-root:not(.hidden)")) {
      return;
    }
    ui.offer.classList.remove("hidden");
    ui.offer.setAttribute("aria-hidden", "false");
    ui.yes.focus();
  }

  function dismissOffer() {
    closeOffer();
    bridge()
      .dismissExplorerOffer()
      .catch(() => {});
  }

  async function takeUploads() {
    const paths = await bridge()
      .takeExplorerUploads()
      .catch(() => []);
    if (paths.length) {
      window.Browse.queueUpload(paths);
      showView("browse");
    }
    return paths.length > 0;
  }

  async function start() {
    bridge().onExplorerUploads(() => void takeUploads());
    const uploading = await takeUploads();
    const menu = await bridge().getExplorerMenu();
    render(menu);
    if (menu.offer && !uploading) {
      setTimeout(openOffer, OFFER_DELAY_MS);
    }
  }

  ui.toggle.addEventListener("change", () => void change(ui.toggle.checked));
  ui.yes.addEventListener("click", () => {
    closeOffer();
    void change(true);
  });
  ui.no.addEventListener("click", dismissOffer);
  ui.backdrop.addEventListener("click", dismissOffer);
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && isOffering()) {
      event.preventDefault();
      dismissOffer();
    }
  });

  if (bridge()) {
    start().catch(() => {});
  }
})();
