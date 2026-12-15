"use strict";
const ceremony = document.querySelector("[data-public-key]");
if (ceremony) {
  const enroll = ceremony.dataset.ceremony === "register";
  const status = ceremony.querySelector("[role=status]");
  const start = ceremony.querySelector("[data-start]");
  async function run() {
    if (start.disabled) return;
    if (enroll && !ceremony.reportValidity()) return;
    start.disabled = true;
    status.textContent = "Trying to communicate with your device.";
    try {
      const options = JSON.parse(ceremony.dataset.publicKey);
      const credential = enroll
        ? await navigator.credentials.create({publicKey: PublicKeyCredential.parseCreationOptionsFromJSON(options)})
        : await navigator.credentials.get({publicKey: PublicKeyCredential.parseRequestOptionsFromJSON(options)});
      if (!credential) throw new Error();
      ceremony.querySelector("[data-response]").value = JSON.stringify(credential.toJSON());
      status.textContent = "We heard back from your device.";
      HTMLFormElement.prototype.submit.call(ceremony);
    } catch (error) {
      status.textContent = error.name === "NotAllowedError" ? "The request was cancelled or timed out. Try again." : "This browser or device could not complete the passkey request.";
      start.disabled = false;
    }
  }
  ceremony.addEventListener("submit", e => { e.preventDefault(); run(); });
  if (!enroll) run();
}
