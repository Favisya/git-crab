"use strict";
const toggle = document.getElementById("reveal");
if (toggle) toggle.addEventListener("click", () => {
  const password = document.getElementById("user_password");
  const reveal = password.type === "password";
  password.type = reveal ? "text" : "password";
  toggle.setAttribute("aria-label", reveal ? toggle.dataset.hide : toggle.dataset.show);
  toggle.setAttribute("aria-pressed", String(reveal));
});
