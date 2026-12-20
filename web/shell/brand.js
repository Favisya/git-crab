// The CE topbar accepts a custom logo URL but owns its localized home link.
(() => {
  const label = document.currentScript.dataset.label;
  const applyLabel = () => {
    const link = document.querySelector(".super-topbar .brand-logo");
    if (link) link.setAttribute("aria-label", label);
    return link;
  };
  if (label && !applyLabel() && document.querySelector(".js-super-topbar")) {
    const observer = new MutationObserver(() => {
      if (applyLabel()) observer.disconnect();
    });
    observer.observe(document.body, { childList: true, subtree: true });
  }

  // The CE router can replace the server's title.
  const name = document.documentElement.dataset.brandName;
  if (!name) return;
  // The Pages wizard reads two English strings from YAML outside Jed.
  if (document.body.dataset.page === "projects:pages:new") {
    const brandWizard = () => {
      const heading = document.querySelector('main h1[data-testid="title"]');
      const description = heading?.nextElementSibling;
      if (!description?.matches('p[data-testid="description"]')) return false;
      for (const element of [heading, description]) {
        element.textContent = element.textContent.replace("GitLab Pages", () => name + " Pages");
      }
      return true;
    };
    if (!brandWizard()) {
      const observer = new MutationObserver(() => {
        if (brandWizard()) observer.disconnect();
      });
      observer.observe(document.body, { childList: true, subtree: true });
    }
  }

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
