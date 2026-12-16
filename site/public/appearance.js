// Apply browser preferences before the first paint, without inline code or external requests.
(function () {
  try {
    var root = document.documentElement;
    var theme = localStorage.getItem("zerohead.theme");
    if (theme === "light" || theme === "dark") root.dataset.theme = theme;
    if (localStorage.getItem("zerohead.design") === "alpine") root.dataset.design = "alpine";
  } catch {
    // Classic and the system colour scheme work without storage.
  }
})();
