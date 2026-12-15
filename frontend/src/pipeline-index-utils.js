import defaultAvatar from '../vendor/gitlab/app/assets/images/no_avatar.png';
import { getParameterByName } from './urls.js';

export const convertToGraphQLId = (type, id) => `gid://gitlab/${type}/${id}`;
export const isGid = (id) => typeof id === 'string' && id.startsWith('gid://gitlab/');
export const getIdFromGraphQLId = (id) => (isGid(id) ? id.slice(id.lastIndexOf('/') + 1) : id);
export const etagQueryHeaders = () => ({});
export const getQueryHeaders = etagQueryHeaders;
export const graphqlEtagPipelinePath = (path, id) => `${path}pipelines/id/${id}`;
export const placeholderImage = defaultAvatar;
export const FIX_PIPELINE_AGENT_PRIVILEGES = [];

export function getInitialFilterParams(params) {
  const ref = getParameterByName('ref', window.location.search, { preservePlus: true });
  return Object.fromEntries(Object.entries({ ...params, ...(ref && { ref }) }).filter(([key, value]) =>
    ['ref', 'source', 'status', 'username'].includes(key) && value,
  ));
}

export function keepLatestDownstreamPipelines(pipelines = []) {
  return pipelines.filter((pipeline) => !(pipeline.source_job ?? pipeline.sourceJob)?.retried);
}

export function setupQueryPollingByVisibility(query, interval) {
  const sync = () => {
    if (document.hidden) query.stopPolling();
    else query.startPolling(Math.min(interval, 8000));
  };
  document.addEventListener('visibilitychange', sync);
  sync();
  return () => {
    document.removeEventListener('visibilitychange', sync);
    query.stopPolling();
  };
}

// The shell owns the horizontal scroll container for the tabs.
export function initScrollingTabs() {}

export const confirmAction = (message) => Promise.resolve(window.confirm(message));
export const confirmJobConfirmationMessage = (_, message) => confirmAction(message);
