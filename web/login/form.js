"use strict";
window.gon = {
  locale: document.documentElement.lang,
  relative_url_root: "", webpack_public_path: "/assets/webpack/",
  sprite_icons: "/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg",
  features: {}, api_version: "v4", gitlab_url: location.origin, secure: location.protocol === "https:",
};
window.gl = { onlySendDuoEvents: true, duoEvents: [] };
const toggle = document.getElementById("reveal");
if (toggle) toggle.addEventListener("click", () => {
  const password = document.getElementById("user_password");
  const reveal = password.type === "password";
  password.type = reveal ? "text" : "password";
  toggle.setAttribute("aria-label", reveal ? toggle.dataset.hide : toggle.dataset.show);
  toggle.setAttribute("aria-pressed", String(reveal));
});
