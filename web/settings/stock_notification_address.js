const optionPrefix = 'listbox-item-';

for (const form of document.querySelectorAll('form[data-notification-address]')) {
  let selectedAddress;

  function rememberSelection(event) {
    const option = event.target.closest('[role="option"]');
    const id = option?.dataset.testid;
    if (id?.startsWith(optionPrefix)) {
      selectedAddress = id.slice(optionPrefix.length);
    }
  }

  form.addEventListener('click', rememberSelection, { capture: true });
  form.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' || event.key === ' ') rememberSelection(event);
  }, { capture: true });

  // CE 19.6.2 submits the old hidden value when selecting an address.
  form.addEventListener('formdata', ({ formData }) => {
    if (selectedAddress !== undefined) {
      formData.set(form.dataset.notificationAddress, selectedAddress);
    }
  });
}
