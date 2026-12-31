// Runs before the first paint so the window never flashes in the wrong colours.
(function () {
  var mode = "dark";
  try {
    mode = localStorage.getItem("td-theme") || mode;
  } catch (e) {}
  var dark = mode === "system" ? matchMedia("(prefers-color-scheme: dark)").matches : mode !== "light";
  document.documentElement.classList.toggle("dark", dark);
})();
