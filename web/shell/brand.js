// The CE topbar accepts a custom logo URL but owns its localized home link.
(() => {
  const label = document.currentScript.dataset.label;
  const applyLabel = () => {
    const link = document.querySelector(".super-topbar .brand-logo, .shell-brand");
    if (link) link.setAttribute("aria-label", label);
    return link;
  };
  if (label && !applyLabel() && document.querySelector(".js-super-topbar")) {
    const observer = new MutationObserver(() => {
      if (applyLabel()) observer.disconnect();
    });
    observer.observe(document.body, { childList: true, subtree: true });
  }

  // Both the CE router and the local shell can replace the server's title.
  const name = document.documentElement.dataset.brandName;
  if (!name) return;
  const element = document.querySelector("title");
  const normalize = () => {
    const title = element.textContent;
    if (title.endsWith(" · " + name)) return;
    const updated = title.replace(/ · (GitLab|Forge|GitCrab)$/, () => " · " + name);
    if (updated !== title) element.textContent = updated;
  };
  normalize();
  new MutationObserver(normalize).observe(element, { childList: true });
})();
