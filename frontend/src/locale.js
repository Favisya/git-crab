import signInMessages from './sign-in.ru.json';
export { default as sprintf } from '../vendor/gitlab/locale/sprintf.js';

export const uiLocale = document.documentElement.dataset.gitlabUiLocale || navigator.language;
const messages = uiLocale.startsWith('ru') ? signInMessages : {};
export const __ = (message) => messages[message] || message;
export const s__ = (message) => messages[message] || message.slice(message.indexOf('|') + 1);
export const n__ = (singular, plural, value) => s__(value === 1 ? singular : plural).replace('%d', String(value));
