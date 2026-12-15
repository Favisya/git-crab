import { mount } from './mount.js';
import '@gitlab/ui/dist/index.css';
import './utilities.css';
import '../vendor/gitlab/app/assets/stylesheets/page_bundles/branches.scss';
import DownloadDropdown from '../vendor/gitlab/vue_shared/components/download_dropdown/download_dropdown.vue';
import BranchSort from '../vendor/gitlab/branches/components/sort_dropdown.vue';
import DivergenceGraph from '../vendor/gitlab/branches/components/divergence_graph.vue';
import TagSort from '../vendor/gitlab/tags/components/sort_dropdown.vue';
import DeleteBranch from '../vendor/gitlab/branches/components/delete_branch_modal.vue';
import DeleteTag from '../vendor/gitlab/tags/components/delete_tag_modal.vue';
import BranchMoreActions from '../vendor/gitlab/branches/components/branch_more_actions.vue';
export { mountRefSelector } from './ref-selector.js';
import tagEvents from '../vendor/gitlab/tags/event_hub';

export function mountFilter(element, { branch, destination, sortOptions, sortedBy }) {
  if (branch) {
    mount(element, BranchSort, { provide: {
      projectBranchesFilteredPath: destination,
      sortOptions: Object.fromEntries(sortOptions),
      showDropdown: sortOptions.length > 0,
      sortedBy,
    } });
  } else {
    mount(element, TagSort, { provide: { filterTagsPath: destination } });
  }
}

export function mountBranchActions(element, props) {
  mount(element, BranchMoreActions, { props });
}

export function mountBranchDivergence(element, props) {
  mount(element, DivergenceGraph, { props });
}

export function mountDeletion(element, { branch, removed, failed }) {
  const modal = {
    extends: branch ? DeleteBranch : DeleteTag,
    data: () => ({ submitting: false }),
    methods: {
      async submitForm() {
        if (this.submitting || this.deleteButtonDisabled) return;
        this.submitting = true;
        try {
          const path = branch ? this.deletePath : this.path;
          const response = await fetch(path, { method: 'DELETE' });
          if (!response.ok) {
            const message = (await response.text()).slice(0, 180);
            throw new Error(message || `HTTP ${response.status}`);
          }
          this.closeModal();
          removed();
        } catch (error) {
          this.closeModal();
          failed(error.message);
        } finally {
          this.submitting = false;
        }
      },
    },
  };
  mount(element, modal);
  return ({ name, endpoint }) => {
    tagEvents.$emit('openModal', { tagName: name, path: endpoint, isProtected: false });
  };
}

export function mountDownload(element, downloadLinks) {
  mount(element, DownloadDropdown, { props: { downloadLinks, downloadArtifacts: [] } });
}
