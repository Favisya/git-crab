import emojiRegex from 'emoji-regex';
import LengthValidator from '../vendor/gitlab/validators/length_validator.js';
import './styles/profile-settings.scss';

const notifications = document.querySelectorAll('.js-vue-notification-dropdown');
if (notifications.length) {
  import('./notification-settings.js').then(({ mountNotificationSettings }) =>
    notifications.forEach(mountNotificationSettings));
}

const form = document.querySelector('.js-edit-user');
if (form) initProfileSettings(form);

function initProfileSettings(form) {
  const save = form.querySelector('.js-password-prompt-btn');
  const avatar = form.querySelector('#user_avatar');
  const notice = document.getElementById('profile-notice');

  // The default CE HAML entry initializes these rules before connecting the form to Rails.
  new LengthValidator({ container: '.js-edit-user' });
  const name = document.getElementById('user_name');
  name.addEventListener('input', () => {
    name.setCustomValidity(emojiRegex().test(name.value) ? 'Invalid field' : '');
  });

  const email = document.getElementById('user_email');
  const password = document.getElementById('user_validation_password');
  if (email && password) {
    const initialAddress = email.value.trim().toLowerCase();
    const updatePassword = () => {
      const changed = email.value.trim().toLowerCase() !== initialAddress;
      password.closest('.form-group').hidden = !changed;
      password.required = changed;
      if (!changed) password.value = '';
    };
    email.addEventListener('input', updatePassword);
    updatePassword();
  }

  function notify(message, error = false) {
    notice.textContent = message;
    notice.classList.toggle('gl-alert-danger', error);
    notice.setAttribute('role', error ? 'alert' : 'status');
    notice.scrollIntoView({ block: 'nearest' });
  }

  document.getElementById('remove-avatar').addEventListener('submit', (event) => {
    if (!window.confirm('Avatar will be removed. Are you sure?')) event.preventDefault();
  });

  form.addEventListener('submit', async (event) => {
    if (event.target !== form) return;
    event.preventDefault();
    if (save.disabled) return;
    save.disabled = true;
    try {
      const response = await fetch(form.action, {
        method: form.method,
        body: new FormData(form),
        headers: { Accept: 'application/json', 'X-Requested-With': 'XMLHttpRequest' },
      });
      const contentType = response.headers.get('content-type') || '';
      const result = contentType.includes('application/json') ? await response.json() : {};
      if (result.avatar_changed) {
        const image = form.querySelector('.avatar-image img');
        const url = new URL(image.src);
        url.searchParams.set('updated', Date.now());
        image.src = url.href;
        avatar.value = '';
        form.querySelector('[form="remove-avatar"]').hidden = false;
      }
      notify(result.message || `Profile could not be updated (HTTP ${response.status}).`,
        !response.ok || result.status === 'error');
    } catch {
      notify('Profile could not be updated. Please try again.', true);
    } finally {
      if (password) password.value = '';
      save.disabled = false;
    }
  });

  const statusButton = document.querySelector('[data-profile-status]');
  const status = document.querySelector('[data-profile-current-status]');
  const showStatus = (value) => {
    status.textContent = value.message || (value.availability === 'busy' ? 'Busy' : '');
  };
  statusButton.addEventListener('click', () => document.dispatchEvent(new Event('forge:set-status')));
  document.addEventListener('forge:status-changed', (event) => showStatus(event.detail));
  document.addEventListener('forge:status-error', (event) => notify(event.detail, true));
  fetch('/api/v4/user/status', { cache: 'no-store' }).then((response) => {
    if (response.ok) return response.json().then(showStatus);
  }).catch(() => {});

  form.dataset.testid = 'form-ready';
}
