import WikiMoreDropdown from '../vendor/gitlab/wikis/components/wiki_more_dropdown.vue';
import CloneWiki from '../vendor/gitlab/wikis/components/clone_wiki_modal.vue';
import DeleteWiki from '../vendor/gitlab/wikis/components/delete_wiki_modal.vue';
import SimpleCopyButton from '../vendor/gitlab/vue_shared/components/simple_copy_button.vue';
import { mount } from './mount.js';
import { __, s__ } from './locale.js';
import toast from './toast.js';

export function mountWikiActions(element, { canDelete, remove, failure, ...provide }) {
  const component = {
    extends: WikiMoreDropdown,
    components: {
      CloneWikiModal: {
        extends: CloneWiki,
        components: {
          SimpleCopyButton: {
            extends: SimpleCopyButton,
            methods: {
              showFeedback(icon, message) {
                if (this.$el.ariaNotify) {
                  SimpleCopyButton.methods.showFeedback.call(this, icon, message);
                } else {
                  toast(message);
                }
              },
            },
          },
        },
        methods: { __, s__ },
      },
      DeleteWikiModal: canDelete ? {
        extends: DeleteWiki,
        data: () => ({ submitting: false }),
        methods: {
          async onSubmit(event) {
            event.preventDefault();
            if (this.submitting) return;
            this.submitting = true;
            try {
              await remove();
            } catch (error) {
              failure(error.message);
            } finally {
              this.submitting = false;
            }
          },
        },
      } : { render: () => null },
    },
  };
  mount(element, component, { provide });
}
