// The stock ref selector's Vuex store expects the subset of Axios responses below.
async function read(project, suffix, params = {}) {
  const address = new URL(
    `/api/v4/projects/${encodeURIComponent(project)}/repository/${suffix}`, location.origin,
  );
  for (const [name, value] of Object.entries(params)) {
    if (value != null && value !== '') address.searchParams.set(name, value);
  }
  const response = await fetch(address, { headers: { Accept: 'application/json' } });
  if (!response.ok) {
    const error = new Error(`HTTP ${response.status}`);
    error.response = { status: response.status };
    throw error;
  }
  return { data: await response.json(), headers: Object.fromEntries(response.headers) };
}

async function notificationSettings(projectId, groupId, changes) {
  const scope = projectId ? `projects/${encodeURIComponent(projectId)}/` :
    groupId ? `groups/${encodeURIComponent(groupId)}/` : '';
  const headers = { Accept: 'application/json' };
  if (changes) headers['Content-Type'] = 'application/json';
  const response = await fetch(`/api/v4/${scope}notification_settings`, {
    method: changes ? 'PUT' : 'GET',
    headers,
    cache: 'no-store',
    body: JSON.stringify(changes),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return { data: await response.json() };
}

export default {
  branches: (project, search, params) => read(project, 'branches', { ...params, search }),
  tags: (project, search) => read(project, 'tags', { search }),
  commit: (project, sha) => read(project, `commits/${encodeURIComponent(sha)}`),
  getNotificationSettings: (projectId, groupId) => notificationSettings(projectId, groupId),
  updateNotificationSettings: notificationSettings,
  async projectUsers(project, query) {
    const url = new URL(`/api/v4/projects/${encodeURIComponent(project)}/members/all`, location.origin);
    if (query) url.searchParams.set('query', query);
    const response = await fetch(url, { headers: { Accept: 'application/json' } });
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return response.json();
  },
};
