import Vue from 'vue';
import ExpiresAtField from '../vendor/gitlab/access_tokens/components/expires_at_field.vue';

export function initExpiresAtField() {
  const element = document.querySelector('.js-access-tokens-expires-at');
  if (!element) return;
  const input = element.querySelector('[data-js-name="expiresAt"]');
  const { minDate, defaultDateOffset, description } = element.dataset;
  const props = {
    inputAttrs: { id: input.id, name: input.name, placeholder: input.placeholder },
    minDate: new Date(`${minDate}T00:00:00`),
    defaultDateOffset: Number(defaultDateOffset),
    description,
  };
  new Vue({ render: (create) => create(ExpiresAtField, { props }) }).$mount(element);
}
