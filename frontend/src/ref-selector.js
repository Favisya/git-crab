import RefSelector from '../vendor/gitlab/vue_shared/components/ref/components/ref_selector.vue';
import { mount } from './mount.js';
import { __ } from './locale.js';
import toast from './toast.js';

const component = {
  extends: RefSelector,
  methods: {
    async onCopyToClipboard() {
      try {
        await navigator.clipboard.writeText(this.selectedRefForDisplay);
        toast(__('Copied'));
      } catch {
        toast(__('Could not copy the selected ref.'));
      }
    },
  },
};

export function mountRefSelector(element, { projectId, selected, defaultBranch, inputName, changed }) {
  mount(element, component, {
    props: {
      projectId,
      value: selected,
      defaultBranch,
      name: inputName,
      useSymbolicRefNames: true,
    },
    attrs: { id: 'ref-select' },
    on: changed ? { input: changed } : undefined,
  });
}
