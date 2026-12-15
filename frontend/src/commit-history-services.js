import DOMPurify from 'dompurify';

export const sanitize = (value) => DOMPurify.sanitize(value, { ALLOWED_TAGS: [], ALLOWED_ATTR: [] });
