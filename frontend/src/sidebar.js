import Vue from 'vue';
import NavItem from '../vendor/gitlab/super_sidebar/components/nav_item.vue';
import { mount } from './mount.js';

const Row = {
  extends: NavItem,
  props: { pinEnabled: Boolean },
  data: () => ({ canClickPinButton: true }),
  mounted() { this.syncPinButton(); },
  updated() { this.syncPinButton(); },
  methods: {
    syncPinButton() {
      const button = this.$el.querySelector('[data-testid=nav-item-pin], [data-testid=nav-item-unpin]');
      if (!button) return;
      button.classList.add('shell-pin-action');
      button.dataset.itemId = this.item.id;
      button.disabled = !this.pinEnabled;
    },
  },
};

export function createSidebar({ supportsPins, togglePin, movePin, movePinBy, emptyLabel }) {
  const pinnedItemIds = Vue.observable({ ids: [] });
  const state = Vue.observable({ items: [], counts: {}, pinEnabled: false });

  function dragEvents(id) {
    return {
      dragstart(event) {
        event.dataTransfer.setData('application/x-forge-nav-pin', id);
        event.dataTransfer.effectAllowed = 'move';
      },
      dragover(event) {
        if (event.dataTransfer.types.includes('application/x-forge-nav-pin')) event.preventDefault();
      },
      drop(event) {
        const source = event.dataTransfer.getData('application/x-forge-nav-pin');
        if (!source || source === id) return;
        event.preventDefault();
        movePin(source, id);
      },
      keydown(event) {
        if (!event.altKey || !['ArrowDown', 'ArrowUp'].includes(event.key)) return;
        if (!event.target.closest('[data-testid=nav-item-link]')) return;
        event.preventDefault();
        movePinBy(id, event.key === 'ArrowDown' ? 1 : -1);
      },
    };
  }

  function mountList(element, items, { pinned = false } = {}) {
    mount(element, {
      render(create) {
        const rows = pinned ? state.items : items;
        const children = rows.map((item) => create(Row, {
          key: item.id || item.link,
          class: 'shell-link-row',
          props: {
            item: { ...item, pill_count: state.counts[item.id] },
            isInPinnedSection: pinned,
            isSubitem: true,
            isStatic: !item.id,
            pinEnabled: state.pinEnabled,
            linkClasses: { 'shell-row': true },
          },
          attrs: { draggable: String(pinned && supportsPins && state.pinEnabled) },
          on: { 'pin-add': togglePin, 'pin-remove': togglePin },
          nativeOn: pinned && supportsPins ? dragEvents(item.id) : undefined,
        }));
        if (pinned && children.length === 0) {
          children.push(create('li', { class: 'shell-empty-pins' }, emptyLabel));
        }
        return create('ul', { class: 'gl-list-none gl-m-0 gl-p-0' }, children);
      },
    }, { provide: { pinnedItemIds, panelSupportsPins: supportsPins, panelType: 'project', glFeatures: {} } });
  }

  return {
    mountList,
    update({ ids, items, counts, pinEnabled }) {
      pinnedItemIds.ids = ids;
      Object.assign(state, { items, counts, pinEnabled });
      return Vue.nextTick();
    },
  };
}
