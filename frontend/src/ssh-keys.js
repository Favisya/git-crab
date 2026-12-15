import './gitlab-runtime.js';
import '../vendor/gitlab/pages/user_settings/ssh_keys/index.js';
import { copyToClipboard } from '../vendor/gitlab/lib/utils/copy_to_clipboard.js';
import emptyState from '@gitlab/svgs/dist/illustrations/empty-state/empty-access-md.svg';
import { getTimeago } from './commit-datetime.js';
import './styles/ssh-keys.scss';

const illustration = document.getElementById('ssh-key-empty-illustration');
if (illustration) illustration.src = emptyState;

const timeago = getTimeago();
document.querySelectorAll('.ssh-key-settings time').forEach((time) => {
  time.textContent = timeago.format(new Date(time.dateTime));
});

const toggle = document.querySelector('[data-testid="crud-action-toggle"]');
const panel = document.getElementById('ssh-key-create-panel');
if (toggle && panel) {
  const setVisible = (visible) => {
    panel.hidden = !visible;
    toggle.hidden = visible;
    toggle.setAttribute('aria-expanded', String(visible));
    (visible ? panel.querySelector('textarea') : toggle).focus();
  };
  toggle.addEventListener('click', () => setVisible(true));
  panel.querySelector('.js-add-ssh-key-validation-cancel').addEventListener('click', () => setVisible(false));
}

const copy = document.querySelector('[data-copy-ssh-key]');
if (copy) {
  const text = document.getElementById('ssh-public-key').textContent;
  const status = document.querySelector('[data-copy-ssh-status]');
  copy.addEventListener('click', async () => {
    try {
      await copyToClipboard(text, copy);
      status.textContent = 'SSH key copied';
    } catch {
      status.textContent = 'Could not copy the SSH key.';
    }
  });
}
