import { GlBadge } from '@gitlab/ui';
import DOMPurify from 'dompurify';
import UserStatusBubble from '../vendor/gitlab/vue_shared/components/user_status_bubble.vue';
import { s__ } from './locale.js';
import { mount } from './mount.js';

export function mountProfileStatus(element, status, emoji) {
  const busy = status.availability === 'busy';
  const customized = status.message?.trim() || status.emoji !== 'speech_balloon';
  if (!busy && !customized) return;

  const message = DOMPurify.sanitize(status.message_html, {
    ALLOWED_TAGS: [],
    ALLOWED_ATTR: [],
    RETURN_DOM_FRAGMENT: true,
  }).textContent;
  mount(element, {
    render(create) {
      const content = [];
      if (busy) {
        content.push(create(GlBadge, { props: { variant: 'warning' } }, s__('UserProfile|Busy')));
      }
      if (customized) {
        content.push(create(UserStatusBubble, { class: 'gl-mt-3' }, [
          create('span', { class: 'gl-tracking-normal', attrs: { title: status.emoji } }, emoji),
          message,
        ]));
      }
      return create('span', { class: 'gl-flex gl-flex-wrap gl-items-baseline gl-gap-2' }, content);
    },
  });
}
