// Sets the theme the owner picked in Settings on <html> before the first paint. A plain script
// file (no inline script, so the hosted app's policy holds), loaded in <head> before the
// stylesheet. web/src/lib/theme.ts does the same when the choice changes; a unit test keeps the
// key and the colours of both files in step.
(function () {
  var KEY = "zerohead.theme";
  var PAGE = { dark: "#191917", light: "#f3f1ec" };
  var choice = null;
  try {
    choice = window.localStorage.getItem(KEY);
    if (window.localStorage.getItem("zerohead.design") === "alpine") {
      document.documentElement.setAttribute("data-design", "alpine");
      PAGE = { dark: "#152724", light: "#faf9f3" };
    }
  } catch (e) {
    // Storage cannot be read: the system's theme applies.
  }
  if (choice === "dark" || choice === "light") document.documentElement.setAttribute("data-theme", choice);
  else choice = null;
  var metas = document.querySelectorAll('meta[name="theme-color"]');
  for (var i = 0; i < metas.length; i++) {
    var system = metas[i].media.indexOf("light") >= 0 ? "light" : "dark";
    metas[i].setAttribute("content", PAGE[choice || system]);
  }
})();
