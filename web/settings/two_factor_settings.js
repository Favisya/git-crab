document.querySelectorAll('[data-factor-action]').forEach((button) => {
  const dialog = document.getElementById(button.dataset.factorAction);
  button.addEventListener('click', () => dialog.showModal());
  dialog.querySelector('[data-close-factor-action]').addEventListener('click', () => dialog.close());
  dialog.addEventListener('close', () => dialog.querySelector('form').reset());
});

document.querySelector('[data-cancel-enrollment]')?.addEventListener('click', (event) => {
  event.currentTarget.closest('details').open = false;
});

const recovery = document.querySelector('[data-recovery-code-page]');
if (recovery) {
  const codeList = recovery.querySelector('[data-testid="recovery-codes"]');
  const codes = Array.from(codeList.querySelectorAll('[data-testid="code-content"]'), (code) => code.textContent);
  const text = codes.join('\n');
  const proceed = recovery.querySelector('[data-testid="proceed-button"]');
  const status = recovery.querySelector('[role="status"]');

  const enableProceed = () => proceed.removeAttribute('aria-disabled');
  proceed.setAttribute('aria-disabled', 'true');
  proceed.addEventListener('click', (event) => {
    if (proceed.getAttribute('aria-disabled') === 'true') event.preventDefault();
  });

  recovery.querySelector('[data-testid="copy-button"]').addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(text);
      status.textContent = 'Recovery codes copied.';
      enableProceed();
    } catch {
      const selected = document.createRange();
      selected.selectNodeContents(codeList);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(selected);
      status.textContent = 'Copy the selected recovery codes.';
    }
  });
  document.addEventListener('copy', () => {
    const selection = window.getSelection().toString();
    if (codes.every((code) => selection.includes(code))) enableProceed();
  });
  recovery.querySelector('[data-download-codes]').addEventListener('click', () => {
    const url = URL.createObjectURL(new Blob([text + '\n'], { type: 'text/plain' }));
    const download = document.createElement('a');
    download.href = url;
    download.download = 'gitlab-recovery-codes.txt';
    download.click();
    URL.revokeObjectURL(url);
    enableProceed();
  });
  recovery.querySelector('[data-print-codes]').addEventListener('click', () => {
    enableProceed();
    window.print();
  });
}
