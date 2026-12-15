import Vue from 'vue';
import translations from '../vendor/gitlab/vue_shared/translate.js';

Vue.use(translations);

export function mount(element, component, { provide, props, attrs, on, apolloProvider } = {}) {
  const app = new Vue({ apolloProvider, provide, render: (create) => create(component, { props, attrs, on }) });
  app.$mount();
  element.append(app.$el);
}
