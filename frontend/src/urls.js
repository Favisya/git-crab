export function getParameterValues(name, address = window.location, options = {}) {
  const { search } = new URL(address, window.location.href);
  const params = options.preservePlus || options.preservePlusForParams?.includes(name)
    ? search.replace(/\+/g, '%2B')
    : search;
  return new URLSearchParams(params).getAll(name);
}

export function getParameterByName(name, address = window.location, options) {
  return getParameterValues(name, address, options)[0] ?? null;
}

export function queryToObject(search, { preservePlusForKeys = [] } = {}) {
  const values = Object.fromEntries(new URLSearchParams(search));
  for (const key of preservePlusForKeys) {
    if (key in values) values[key] = getParameterByName(key, search, { preservePlus: true });
  }
  return values;
}

export function mergeUrlParams(values, address) {
  const url = new URL(address, location.href);
  for (const [name, value] of Object.entries(values)) {
    if (value == null) url.searchParams.delete(name);
    else url.searchParams.set(name, value);
  }
  return url.href;
}

export function visitUrl(address) {
  const url = new URL(address, location.href);
  if (url.origin !== location.origin) throw new TypeError('Expected a same-origin GitLab route');
  location.assign(url.href);
}

export function setUrlFragment(address, fragment) {
  const url = new URL(address, location.href);
  url.hash = fragment;
  return url.href;
}

export function getHTTPProtocol(address) {
  return new URL(address || location.href).protocol.slice(0, -1);
}

export function setUrlParams(values, { url = location.href, clearParams = false } = {}) {
  const address = new URL(url, location.href);
  if (clearParams) address.search = '';
  return mergeUrlParams(values, address);
}

export function updateHistory({ state = {}, title = '', url, replace = false } = {}) {
  window.history[replace ? 'replaceState' : 'pushState'](state, title, url);
}

export const cleanLeadingSeparator = (value) => value.replace(/^\//, '');
export const encodeUrlHash = (url) => url.replace(/#/g, '%23');
export const escapeFileUrl = (path) => encodeURIComponent(path).replace(/%2F/g, '/');
export const parseUrlPathname = (url) => new URL(url, window.location.href).pathname;

export function joinPaths(...paths) {
  return paths.filter(Boolean).reduce((joined, path) => {
    return joined ? `${joined.replace(/\/+$/, '')}/${path.replace(/^\/+/, '')}` : path;
  }, '');
}

export function buildURLwithRefType({ base = window.location.origin, path, refType }) {
  const url = new URL('', base);
  url.pathname = path;
  if (refType) url.searchParams.set('ref_type', refType.toLowerCase());
  return url.pathname + url.search;
}
