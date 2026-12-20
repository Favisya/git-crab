const enablePointerEvents = () => {
  setTimeout(() => {
    document.getElementById('container').classList.remove('gl-pointer-events-none');
  }, 500);
}

window.addEventListener('focus', enablePointerEvents, { once: true });
window.addEventListener('mousemove', enablePointerEvents, { once: true });
