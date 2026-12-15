import { uiLocale as locale } from './locale.js';
export const DEFAULT_DATE_TIME_FORMAT = 'timeAgo';
export const DATE_TIME_FORMATS = [DEFAULT_DATE_TIME_FORMAT];
export const timeagoLanguageCode = locale;
export const newDate = (value) => new Date(value);
export const getDateInFuture = (date, days) => new Date(new Date(date).setDate(date.getDate() + days));
export const isValidDate = (date) => Number.isFinite(date.getTime());
export const toISODateFormat = (date) => [date.getFullYear(), date.getMonth() + 1, date.getDate()]
  .map((value, index) => String(value).padStart(index === 0 ? 4 : 2, '0')).join('-');
export const calculateRemainingMilliseconds = (value) => Math.max(new Date(value).getTime() - Date.now(), 0);
export function formatTime(milliseconds) {
  const seconds = Math.round(milliseconds / 1000);
  return [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60, seconds % 60]
    .map((part) => String(part).padStart(2, '0')).join(':');
}
export const localeDateFormat = {
  asDateTimeFullWithWeekday: new Intl.DateTimeFormat(locale, { dateStyle: 'full', timeStyle: 'medium' }),
  asTime: new Intl.DateTimeFormat(locale, { timeStyle: 'short' }),
};

export function getWeekdayNames() {
  const formatter = new Intl.DateTimeFormat(locale, { weekday: 'long', timeZone: 'UTC' });
  return Array.from({ length: 7 }, (_, day) => formatter.format(Date.UTC(2026, 0, 4 + day)));
}

export function formatTimezone({ offset, name }) {
  const hours = Number(offset) / 3600;
  const displayed = hours ? `${hours > 0 ? '+' : ''}${hours}` : ' 0';
  return `[UTC${displayed}] ${name}`;
}

export function getTimeago() {
  const formatter = new Intl.RelativeTimeFormat(locale, { numeric: 'always' });
  return { format(date) {
    const seconds = (date.getTime() - Date.now()) / 1000;
    const intervals = [
      ['year', 31536000], ['month', 2592000], ['week', 604800],
      ['day', 86400], ['hour', 3600], ['minute', 60],
    ];
    for (const [unit, length] of intervals) {
      if (Math.abs(seconds) >= length) return formatter.format(Math.trunc(seconds / length), unit);
    }
    return formatter.format(Math.trunc(seconds), 'second');
  } };
}
