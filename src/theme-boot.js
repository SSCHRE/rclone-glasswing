(() => {
  let theme = "glass";
  try {
    const saved = localStorage.getItem("glasswing.theme");
    if (saved === "catppuccin") {
      theme = saved;
    }
  } catch {}
  document.documentElement.dataset.theme = theme;
})();
