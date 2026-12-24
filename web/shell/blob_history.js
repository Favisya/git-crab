// A reloaded blob has no tree router. A same-document Back can still
// restore a tree URL from before the reload, including its ref_type.
const projectRoot = document.getElementById('js-repository-blob-header-app')?.dataset.projectRootPath;
if (projectRoot) {
  window.addEventListener('popstate', () => {
    if (location.pathname.startsWith(`${projectRoot}/-/tree/`) || location.pathname === projectRoot) {
      location.reload();
    }
  });
}
