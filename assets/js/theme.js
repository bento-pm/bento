// Theme picker in Settings → Preferences. Applies at once; the cookie lets the
// server render the right data-theme on later loads, so there is no flash.
document.querySelectorAll("[data-theme-select]").forEach((select) => {
  select.addEventListener("change", () => {
    document.documentElement.dataset.theme = select.value;
    document.cookie = `bento_theme=${select.value}; path=/; max-age=31536000; samesite=lax`;
  });
});
