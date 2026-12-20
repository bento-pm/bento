// Workspace form: live logo/initials preview, URL key derived from the name
// until the user edits it, and the 512 KB limit checked before upload.
const form = document.querySelector("[data-ws-form]");
if (form) {
  const name = form.querySelector("[data-ws-name]");
  const url = form.querySelector("[data-ws-url]");
  const file = form.querySelector("[data-ws-file]");
  const preview = form.querySelector("[data-ws-preview]");
  let urlTouched = url.value !== "";
  let uploaded = false;

  const slug = (s) => s.toLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "")
    .replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 32).replace(/-+$/, "");
  const initials = (s) => s.trim().split(/\s+/).slice(0, 2).map((w) => w[0] || "").join("").toUpperCase();
  const color = () => form.querySelector("[data-ws-color]:checked")?.value || "indigo";

  const drawInitials = () => {
    if (uploaded || preview.querySelector("img")) return;
    const span = document.createElement("span");
    span.className = "ws-icon ws-icon-xl";
    span.style.setProperty("--ws-color", `var(--color-${color()})`);
    span.textContent = initials(name.value);
    preview.replaceChildren(span);
  };

  name.addEventListener("input", () => {
    if (!urlTouched) url.value = slug(name.value);
    drawInitials();
  });
  url.addEventListener("input", () => { urlTouched = url.value !== ""; });
  form.addEventListener("change", (e) => {
    if (e.target.matches("[data-ws-color]")) drawInitials();
    if (e.target.name === "remove_icon" && e.target.checked) {
      preview.querySelector("img")?.remove();
      uploaded = false;
      drawInitials();
    }
  });
  file.addEventListener("change", () => {
    const f = file.files[0];
    if (!f) return;
    if (f.size > 512 * 1024) {
      alert("Logo must be 512 KB or smaller.");
      file.value = "";
      return;
    }
    const img = document.createElement("img");
    img.className = "ws-icon ws-icon-xl";
    img.alt = "";
    img.src = URL.createObjectURL(f);
    preview.replaceChildren(img);
    uploaded = true;
  });
}
