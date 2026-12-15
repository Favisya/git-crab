import Vue from 'vue';
import StatusBadge from '../vendor/gitlab/issuable/components/status_badge.vue';
import ArchivedBadge from '../vendor/gitlab/issuable/components/archived_badge.vue';
import ImportedBadge from '../vendor/gitlab/vue_shared/components/imported_badge.vue';
import { __ } from './locale.js';
import { mount } from './mount.js';

export function mountStatusBadge(element, { issuableType, state, isDraft, archived, imported }) {
  const status = Vue.observable({ state });
  const Archive = { extends: ArchivedBadge, methods: { __ } };
  const Imported = { extends: ImportedBadge, methods: { __ } };
  mount(element, {
    render(create) {
      const badges = [
        archived
          ? create(Archive, { props: { issuableType } })
          : create(StatusBadge, { props: { issuableType, state: status.state, isDraft } }),
      ];
      if (imported) badges.push(create(Imported));
      return create('span', { class: 'gl-inline-flex gl-items-center gl-gap-2' }, badges);
    },
  }, { provide: { glFeatures: { showMergeRequestStatusDraft: false } } });
  return (next) => { status.state = next; };
}

export { mountProfileStatus } from './profile-status.js';
