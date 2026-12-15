import CiIcon from '../vendor/gitlab/vue_shared/components/ci_icon/ci_icon.vue';
import { __ } from './locale.js';
import { mount } from './mount.js';
export { mountPipelineStages } from './ci-stages.js';

const statusDetails = {
  created: ['Created', 'created'],
  waiting_for_resource: ['Waiting for resource', 'pending'],
  waiting_for_callback: ['Waiting for callback', 'pending'],
  preparing: ['Preparing', 'preparing'],
  pending: ['Pending', 'pending'],
  running: ['Running', 'running'],
  success: ['Passed', 'success'],
  failed: ['Failed', 'failed'],
  canceling: ['Canceling', 'canceled'],
  canceled: ['Canceled', 'canceled'],
  skipped: ['Skipped', 'skipped'],
  warning: ['Passed with warnings', 'warning'],
  manual: ['Manual', 'manual'],
  scheduled: ['Scheduled', 'scheduled'],
};

export function statusDetailsFor(state, detailsPath) {
  const [text, icon] = statusDetails[state] ?? [state, 'notfound'];
  const label = __(text);
  return { text: label, label, tooltip: label, group: state, icon: `status_${icon}`, detailsPath };
}

export function mountStatus(element, state, detailsPath) {
  mount(element, CiIcon, {
    props: { status: statusDetailsFor(state, detailsPath), showStatusText: true },
  });
}
