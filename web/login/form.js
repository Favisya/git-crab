"use strict";
window.gon = {
  locale: document.documentElement.lang,
  relative_url_root: "", webpack_public_path: "/assets/webpack/",
  sprite_icons: "/assets/icons-c33971e20f30a791de3ca935bad7098d65eac64b537ff98fed28c2589f917fd9.svg",
  features: {}, api_version: "v4", gitlab_url: location.origin, secure: location.protocol === "https:",
};
window.gl = { onlySendDuoEvents: true, duoEvents: [] };
const webauthn = document.querySelector('meta[name="webauthn-options"]');
if (webauthn) window.gon.webauthn = { options: webauthn.content };
