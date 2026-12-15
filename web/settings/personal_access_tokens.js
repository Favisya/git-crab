(() => {
  const granular = document.getElementById('js-create-granular-token-app');
  const form = granular || document.getElementById('js-create-legacy-token-app');
  const app = document.getElementById('js-personal-access-token-app');
  const notice = document.getElementById('token-notice');
  const secret = document.getElementById('token-secret');
  const secretValue = document.getElementById('token-value');

  function error(message = '') {
    notice.textContent = message;
    notice.hidden = !message;
  }

  function showSecret(value) {
    secretValue.value = value;
    secret.hidden = false;
    secretValue.focus();
    secretValue.select();
  }

  async function submit(path, body) {
    const response = await fetch(path, {
      method: 'POST',
      cache: 'no-store',
      headers: { 'Content-Type': 'application/json', Accept: 'application/json' },
      body: JSON.stringify(body),
    });
    const data = await response.json();
    if (!response.ok || data.errors?.length) {
      throw new Error(data.errors?.map(value => value.message || value).join('. ') || 'The request failed.');
    }
    return data;
  }

  if (granular) {
    const container = document.getElementById('granular-scopes');
    const template = document.getElementById('granular-scope-template');

    function appendScope() {
      const row = template.content.firstElementChild.cloneNode(true);
      const access = row.querySelector('[name="access"]');
      const resources = row.querySelector('[name="resourceIds"]');
      function updateResources() {
        const selected = access.value === 'SELECTED_MEMBERSHIPS';
        resources.closest('label').hidden = !selected;
        resources.disabled = !selected;
        resources.required = selected;
      }
      access.addEventListener('change', updateResources);
      row.querySelector('[data-remove-scope]').addEventListener('click', () => {
        if (container.children.length > 1) row.remove();
      });
      updateResources();
      container.append(row);
    }

    document.getElementById('add-resource-permissions').addEventListener('click', appendScope);
    appendScope();
  }

  if (form) {
    form.addEventListener('submit', async (event) => {
      event.preventDefault();
      error();
      const fields = new FormData(form);
      const scopes = fields.getAll('scopes');
      if (!granular && !scopes.length) {
        error('Select at least one scope.');
        return;
      }
      const button = form.querySelector('button');
      button.disabled = true;
      try {
        let token;
        const description = fields.get('description');
        const name = fields.get('name');
        const expiresAt = fields.get('expires_at');
        if (granular) {
          const selected = (row, field) => [...row.querySelector(`[name="${field}"]`).selectedOptions]
            .map(option => option.value);
          const granularScopes = [...document.querySelectorAll('[data-grant]')].map(row => {
            const access = row.querySelector('[name="access"]').value;
            return {
              access,
              permissions: selected(row, 'permissions'),
              resourceIds: access === 'SELECTED_MEMBERSHIPS' ? selected(row, 'resourceIds') : [],
            };
          });
          const { data } = await submit('/api/graphql', {
            query: `mutation createGranularPersonalAccessToken($input: PersonalAccessTokenCreateInput!) {
              personalAccessTokenCreate(input: $input) { token errors }
            }`,
            variables: { input: { name, description, expiresAt, granularScopes } },
          });
          const result = data.personalAccessTokenCreate;
          if (result.errors.length) throw new Error(result.errors.join('. '));
          token = result.token;
        } else {
          const result = await submit(form.action, { name, description, expires_at: expiresAt, scopes });
          token = result.token;
        }
        form.hidden = true;
        showSecret(token);
      } catch (failure) {
        error(failure.message);
      } finally {
        button.disabled = false;
      }
    });
    return;
  }
  if (!app) return;

  const filter = document.getElementById('token-filter');
  const parameters = new URLSearchParams(location.search);
  const rows = document.querySelector('#js-tokens-app tbody');
  const previous = document.getElementById('token-previous');
  const next = document.getElementById('token-next');
  const count = document.getElementById('token-count');
  const id = 'gid://gitlab/User/' + app.dataset.userId;
  let pageInfo;

  for (const [name, value] of parameters) {
    const input = filter.elements.namedItem(name);
    if (input instanceof HTMLInputElement ||
        (input instanceof HTMLSelectElement && [...input.options].some(option => option.value === value))) {
      input.value = value;
    }
  }

  function cell(row, value) {
    row.insertCell().textContent = value;
  }

  function tokenRow(token) {
    const row = rows.insertRow();
    const formatDate = date => date?.slice(0, 10) || 'Never';
    cell(row, token.name);
    if (token.description) {
      const description = document.createElement('p');
      description.className = 'gl-text-subtle';
      description.textContent = token.description;
      row.cells[0].append(description);
    }
    cell(row, token.scopes.flatMap(scope => scope.permissions?.map(permission => permission.name) || [scope.value])
      .join(', '));
    cell(row, formatDate(token.createdAt));
    cell(row, formatDate(token.expiresAt));
    cell(row, formatDate(token.lastUsedAt));
    if (token.lastUsedIps.length) {
      row.cells[4].title = token.lastUsedIps.join(', ');
    }
    cell(row, token.revoked ? 'Revoked' : token.active ? 'Active' : 'Expired');
    const actions = row.insertCell();
    if (token.active) {
      for (const action of ['Rotate', 'Revoke']) {
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'btn btn-default btn-sm gl-button gl-mr-2';
        button.textContent = action;
        button.addEventListener('click', () => changeToken(token.id, action, button));
        actions.append(button);
      }
    }
  }

  async function loadPage(pagination = { first: 20 }) {
    previous.disabled = next.disabled = true;
    const state = filter.elements.state.value;
    try {
      const { data } = await submit('/api/graphql', {
        query: `query getUserPersonalAccessTokens($id: UserID, $state: AccessTokenState, $sort: AccessTokenSort, $search: String,
          $first: Int, $last: Int, $after: String, $before: String) {
          user(id: $id) { personalAccessTokens(state: $state, sort: $sort, search: $search, first: $first, last: $last, after: $after, before: $before) {
            count nodes { id name description revoked active createdAt expiresAt lastUsedAt lastUsedIps scopes { ... on AccessTokenLegacyScope { value } ... on AccessTokenGranularScope { permissions { name } } } }
            pageInfo { startCursor endCursor hasNextPage hasPreviousPage }
          } }
        }`,
        variables: {
          id,
          state: state === 'all' ? null : state.toUpperCase(),
          sort: filter.elements.sort.value.toUpperCase(),
          search: filter.elements.search.value || null,
          ...pagination,
        },
      });
      const tokens = data.user.personalAccessTokens;
      rows.replaceChildren();
      tokens.nodes.forEach(tokenRow);
      count.textContent = tokens.count === 1 ? '1 token' : `${tokens.count} tokens`;
      pageInfo = tokens.pageInfo;
      previous.disabled = !pageInfo.hasPreviousPage;
      next.disabled = !pageInfo.hasNextPage;
    } catch (failure) {
      error(failure.message);
    }
  }

  async function changeToken(id, action, button) {
    if (!window.confirm(`${action} this personal access token?`)) return;
    button.disabled = true;
    error();
    const rotation = action === 'Rotate';
    const operation = rotation ? 'personalAccessTokenRotate' : 'personalAccessTokenRevoke';
    try {
      const { data } = await submit('/api/graphql', {
        query: `mutation($id: PersonalAccessTokenID!) { ${operation}(input: {id: $id}) { errors ${rotation ? 'token' : ''} } }`,
        variables: { id },
      });
      const result = data[operation];
      if (result.errors.length) throw new Error(result.errors.join('. '));
      if (rotation) showSecret(result.token);
      await loadPage();
    } catch (failure) {
      error(failure.message);
    } finally {
      button.disabled = false;
    }
  }

  previous.addEventListener('click', () => loadPage({ last: 20, before: pageInfo.startCursor }));
  next.addEventListener('click', () => loadPage({ first: 20, after: pageInfo.endCursor }));
  document.getElementById('token-secret-dismiss').addEventListener('click', () => {
    secretValue.value = '';
    secret.hidden = true;
  });
  window.addEventListener('pagehide', () => { secretValue.value = ''; });
  loadPage();
})();
