// Values consumed by the stock ref selector and its store.
export { convertObjectPropsToCamelCase } from '@gitlab/frontend-utils';
export const DEFAULT_DEBOUNCE_AND_THROTTLE_MS = 250;
export const DRAWER_Z_INDEX = 252;
export const HTTP_STATUS_NOT_FOUND = 404;
export const BV_HIDE_TOOLTIP = 'bv::hide::tooltip';
export const BV_SHOW_TOOLTIP = 'bv::show::tooltip';
export const NO_SCROLL_TO_HASH_CLASS = 'js-no-scroll-to-hash';
export const TRUNCATE_WIDTH_DEFAULT_WIDTH = 80;
export const TRUNCATE_WIDTH_DEFAULT_FONT_SIZE = 12;
export const isLoggedIn = () => Boolean(window.gon?.current_user_id);
export const isInIssuePage = () => /\/-\/(issues|work_items)\//.test(location.pathname);
export const isInMRPage = () => location.pathname.includes('/-/merge_requests/');
export const isInEpicPage = () => location.pathname.includes('/-/epics/');

// The login adapter persists the locale through the Rust session route.
export function setCookie(name, value) {
  document.cookie = `${encodeURIComponent(name)}=${encodeURIComponent(value)}; Path=/; SameSite=Lax`;
}
