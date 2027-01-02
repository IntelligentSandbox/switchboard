// Loaded before anything is drawn, so that the page never flashes in the wrong theme or moves its sidebar.
// The choices are kept per browser. Without one, the theme follows the system.
function applyTheme() {
  document.documentElement.dataset.theme = localStorage.getItem("theme") || "";
}
/** The sidebar shows only its icons if the user collapsed it, and always in a narrow window. */
const narrow = matchMedia("(max-width: 900px)");
function applySidebar() {
  document.documentElement.classList.toggle("slim", narrow.matches || localStorage.getItem("sidebar") === "slim");
}
applyTheme();
applySidebar();
narrow.addEventListener("change", applySidebar);
addEventListener("storage", () => { applyTheme(); applySidebar(); }); // chosen in another tab
