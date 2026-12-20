export function captureException(error) {
  console.error(error);
}

export default {
  async get(endpoint) {
    const url = new URL(endpoint, location.href);
    if (url.origin !== location.origin) throw new Error('Invalid API endpoint');
    const response = await fetch(url, { headers: { Accept: 'application/json' } });
    if (!response.ok) throw new Error(response.statusText);
    return { data: await response.json() };
  },
};
