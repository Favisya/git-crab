const toolbar = document.querySelector("#forge-stock-file-toolbar");
const actions = document.querySelector("#forge-file-actions");
const dialog = document.querySelector("#forge-delete-file");

if (toolbar) {
  function showSupportedActions() {
    if (actions) {
      const ide = toolbar.querySelector('[data-testid="action-dropdown"]');
      if (ide) ide.style.setProperty("display", "none", "important");
    }
    if (!dialog) {
      const remove = toolbar.querySelector('[data-testid="delete"]');
      if (remove) remove.style.setProperty("display", "none", "important");
    }
  }
  showSupportedActions();
  new MutationObserver(showSupportedActions).observe(toolbar, {childList: true, subtree: true});
}

if (dialog) {
  const form = dialog.querySelector("form");
  const submit = form.querySelector('button[type="submit"]');
  const error = form.querySelector('[role="alert"]');
  document.addEventListener("click", event => {
    if (!event.target.closest('#forge-stock-file-toolbar [data-testid="delete"]')) return;
    event.preventDefault();
    event.stopPropagation();
    error.hidden = true;
    dialog.showModal();
  }, true);
  form.querySelector("[data-cancel]").onclick = () => dialog.close();
  form.onsubmit = async event => {
    event.preventDefault();
    submit.disabled = true;
    error.hidden = true;
    try {
      const response = await fetch(form.action, {
        method: "DELETE",
        headers: {"Content-Type": "application/json"},
        body: JSON.stringify({
          branch: form.dataset.branch,
          commit_message: form.elements.commit_message.value,
          last_commit_id: form.dataset.lastCommitId,
        }),
      });
      if (response.status !== 204) {
        const payload = await response.json().catch(() => null);
        throw new Error(payload?.message || `Could not delete the file (${response.status})`);
      }
      const {returnTo, rootTree} = form.dataset;
      // Git removes an empty directory when its last file disappears.
      if (returnTo !== rootTree) {
        const parent = await fetch(returnTo, {method: "HEAD"}).catch(() => null);
        location.assign(parent?.ok ? returnTo : rootTree);
      } else {
        location.assign(rootTree);
      }
    } catch (failure) {
      error.textContent = failure.message;
      error.hidden = false;
    } finally {
      submit.disabled = false;
    }
  };
}
