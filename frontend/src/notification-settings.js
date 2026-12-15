import NotificationsDropdown from '../vendor/gitlab/notifications/components/notifications_dropdown.vue';
import { i18n } from '../vendor/gitlab/notifications/constants.js';
import { mount } from './mount.js';
import Api from './ref-api.js';

export async function mountNotificationSettings(element) {
  try {
    const { groupId, projectId, notificationLevel } = element.dataset;
    const level = notificationLevel || (await Api.getNotificationSettings(projectId, groupId)).data.level;
    mount(element, NotificationsDropdown, {
      provide: {
        dropdownItems: [...(groupId || projectId ? ['global'] : []), 'watch', 'participating', 'mention', 'disabled'],
        projectId,
        groupId,
        initialNotificationLevel: level,
        helpPagePath: 'https://docs.gitlab.com/user/profile/notifications/',
        showLabel: true,
      },
    });
  } catch {
    element.setAttribute('role', 'alert');
    element.textContent = i18n.loadNotificationLevelErrorMessage;
  } finally {
    element.removeAttribute('aria-busy');
  }
}
