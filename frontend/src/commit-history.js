import './gitlab-runtime.js';
import Vue from 'vue';
import VueApollo from 'vue-apollo';
import { ApolloClient, ApolloLink, InMemoryCache, Observable } from '@apollo/client/core';
import { copyToClipboard } from '../vendor/gitlab/lib/utils/copy_to_clipboard.js';
import { CLIPBOARD_SUCCESS_EVENT, CLIPBOARD_ERROR_EVENT } from './clipboard-ui.js';
import History from './commit-history.vue';
import toast from './toast.js';
import { mount } from './mount.js';
import './styles/commit-history.scss';

Vue.use(VueApollo);

const element = document.getElementById('js-commit-list');
const history = JSON.parse(element.dataset.history);
element.removeAttribute('data-history');

// The original row requests its description when opened. The same Git read has
// already supplied these bodies, so fulfill that query locally without a second fetch.
const bodies = new Map(history.commits.map(({ sha, description }) => [sha, description]));
const link = new ApolloLink(({ variables }) => new Observable((observer) => {
  const { ref } = variables;
  observer.next({ data: { project: { id: String(history.projectId), repository: {
    commit: { id: ref, descriptionHtml: bodies.get(ref) || '' },
  } } } });
  observer.complete();
}));
const client = new ApolloClient({ link, cache: new InMemoryCache({ addTypename: false }) });
const apolloProvider = new VueApollo({ defaultClient: client });
mount(element, History, {
  props: { history },
  provide: { projectId: history.projectId, projectRootPath: history.projectPath, projectFullPath: history.projectPath.slice(1) },
  apolloProvider,
});

element.addEventListener('click', async (event) => {
  const button = event.target.closest('[data-clipboard-text]');
  if (!button) return;
  try {
    await copyToClipboard(button.dataset.clipboardText, button);
    if (typeof button.ariaNotify === 'function') button.dispatchEvent(new Event(CLIPBOARD_SUCCESS_EVENT));
    else toast('Copied to clipboard.');
  } catch {
    if (typeof button.ariaNotify === 'function') button.dispatchEvent(new Event(CLIPBOARD_ERROR_EVENT));
    else toast('Copy failed. Please manually copy the value.');
  }
});
