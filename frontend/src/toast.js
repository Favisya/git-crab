// Adapt GitLab's global toast bus to the existing shell status region.
export default function toast(message) {
  const body = document.querySelector('#notice');
  if (!body) return;
  body.textContent = message;
  body.hidden = false;
}
