// Settings forms with an image (workspace logo, profile photo): live preview of the
// picked file or of the initials, 512 KB checked before upload, and for workspaces
// the URL key derived from the name until the user edits it.
const form = document.querySelector("[data-form]");
if (form) {
  const name = form.querySelector("[data-name]");
  const url = form.querySelector("[data-url]");
  const file = form.querySelector("[data-file]");
  const preview = form.querySelector("[data-preview]");
  const shape = preview.dataset.previewClass;
  let urlTouched = !url || url.value !== "";
  let uploaded = false;
  const removeButton = form.querySelector("[data-remove-button]");

  const slug = (s) => s.toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "")
    .replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 32).replace(/-+$/, "");
  const initials = (s) => s.trim().split(/\s+/).slice(0, 2).map((w) => w[0] || "").join("").toUpperCase();

  const drawInitials = () => {
    if (uploaded || preview.querySelector("img")) return;
    const span = document.createElement("span");
    span.className = shape;
    const color = form.querySelector("[data-color]:checked")?.value;
    if (color) span.style.setProperty("--ws-color", `var(--color-${color})`);
    span.textContent = initials(name.value);
    preview.replaceChildren(span);
  };

  name.addEventListener("input", () => {
    if (!urlTouched) url.value = slug(name.value);
    drawInitials();
  });
  url?.addEventListener("input", () => { urlTouched = url.value !== ""; });
  form.addEventListener("change", (e) => {
    if (e.target.matches("[data-color]")) drawInitials();
    if (e.target.matches("[data-remove]") && e.target.checked) {
      preview.querySelector("img")?.remove();
      file.value = "";
      uploaded = false;
      drawInitials();
      removeButton.hidden = true;
    }
  });
  file.addEventListener("change", () => {
    const f = file.files[0];
    if (!f) return;
    if (f.size > 512 * 1024) {
      alert("The image must be 512 KB or smaller.");
      file.value = "";
      return;
    }
    const img = document.createElement("img");
    img.className = shape;
    img.alt = "";
    img.src = URL.createObjectURL(f);
    preview.replaceChildren(img);
    uploaded = true;
    form.querySelector("[data-remove]").checked = false;
    removeButton.hidden = false;
  });
}
