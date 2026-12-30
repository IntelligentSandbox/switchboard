// Loaded before anything is drawn, so that the page never flashes in the wrong theme.
// The choice is kept per browser. Without one, the page follows the system.
function applyTheme() {
  document.documentElement.dataset.theme = localStorage.getItem("theme") || "";
}
applyTheme();
addEventListener("storage", applyTheme); // chosen in another tab
