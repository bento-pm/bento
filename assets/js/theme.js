// Cycles system → light → dark. The cookie lets the server render the right
// data-theme on the next page load, so there is no flash of the wrong theme.
const ORDER = ["system", "light", "dark"];
const LABEL = { system: "System", light: "Light", dark: "Dark" };

document.querySelectorAll("[data-theme-toggle]").forEach((btn) => {
  btn.addEventListener("click", () => {
    const root = document.documentElement;
    const current = ORDER.includes(root.dataset.theme) ? root.dataset.theme : "system";
    const next = ORDER[(ORDER.indexOf(current) + 1) % ORDER.length];
    root.dataset.theme = next;
    document.cookie = `bento_theme=${next}; path=/; max-age=31536000; samesite=lax`;
    btn.querySelector("[data-theme-label]").textContent = LABEL[next];
  });
});
