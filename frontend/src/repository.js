import CompactCode from '../vendor/gitlab/repository/components/code_dropdown/compact_code_dropdown.vue';
import CloneItem from '../vendor/gitlab/repository/components/code_dropdown/code_dropdown_clone_item.vue';
import { mount } from './mount.js';
import { __, s__ } from './locale.js';
import toast from './toast.js';
export { mountRefSelector } from './ref-selector.js';
export { mountRepositoryTable } from './repository-table.js';

const CodeDropdownCloneItem = {
  extends: CloneItem,
  methods: {
    async onCopyUrl() {
      try {
        await navigator.clipboard.writeText(this.link);
        toast(__('Copied'));
      } catch {
        const input = this.$el.querySelector('input');
        input?.focus();
        input?.select();
      }
    },
  },
};

export function mountCodeMenu(element, props) {
  mount(element, {
    extends: CompactCode,
    components: { CodeDropdownCloneItem },
    methods: { __, s__ },
  }, { props });
}
