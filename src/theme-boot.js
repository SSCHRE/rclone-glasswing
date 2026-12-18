(() => {
  let theme = "glass";
  try {
    document.documentElement.classList.toggle("has-system-titlebar", localStorage.getItem("glasswing.titlebar") === "system");
    const saved = localStorage.getItem("glasswing.theme");
    if (saved === "catppuccin") {
      theme = saved;
    }
  } catch {}
  document.documentElement.dataset.theme = theme;
})();
