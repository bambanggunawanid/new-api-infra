// Brand + theme wiring for simple static pages (terms, privacy, 404).
import { applyBrand, config } from "/assets/js/site.js";

applyBrand();
document.title = document.title.replace(/BlanceAI/g, config.brand.name);
for (const el of document.querySelectorAll("[data-support-email]")) {
  if (config.links.supportEmail) {
    el.textContent = config.links.supportEmail;
    el.setAttribute("href", `mailto:${config.links.supportEmail}`);
  }
}
