import { ApolloClient, ApolloLink, HttpLink, InMemoryCache, Observable } from '@apollo/client/core';
import { statusDetailsFor } from './ci.js';
import { jobStatusDetails, unscheduleJob } from './ci-stages.js';
import { convertToGraphQLId, getIdFromGraphQLId } from './pipeline-index-utils.js';

const jobOrder = ['running', 'pending', 'canceling', 'failed', 'canceled', 'manual',
  'warning', 'success', 'created', 'scheduled', 'skipped'];
const idPreferenceKey = (username) => `gitlab-ui.pipeline-id.${username}`;

export function pipelineIdPreference(username) {
  return localStorage.getItem(idPreferenceKey(username)) === 'iid' ? 'iid' : 'id';
}

async function json(path, options) {
  const response = await fetch(path, { headers: { Accept: 'application/json' }, ...options });
  if (!response.ok) throw new Error(`HTTP ${response.status} while loading pipeline data.`);
  return response.json();
}

function formatRow(row, project) {
  const { projectId, projectPath, fullPath } = project;
  const path = `${projectPath}/-/pipelines/${row.id}`;
  const status = statusDetailsFor(row.status, path);
  const commitPath = `${projectPath}/-/commit/${row.sha}`;
  const refName = row.branch.split('/').map(encodeURIComponent).join('/');
  const refPath = `${projectPath}/-/commits/${refName}?ref_type=${row.tag ? 'tags' : 'heads'}`;
  const stages = row.stages.map(({ name, statuses }) => ({
    id: convertToGraphQLId('Ci::Stage', `${row.id}:${encodeURIComponent(name)}`),
    name,
    detailedStatus: statusDetailsFor(jobOrder.find((candidate) => statuses.includes(candidate)) ?? 'pending'),
  }));
  return {
    id: convertToGraphQLId('Ci::Pipeline', row.id),
    iid: String(row.iid),
    path,
    name: null,
    type: row.tag ? 'tag' : 'branch',
    ref: { name: row.branch, path: refPath, tag: row.tag },
    refPath: `refs/${row.tag ? 'tags' : 'heads'}/${row.branch}`,
    refUrl: refPath,
    source: row.source,
    latest: row.latest,
    finishedAt: row.finished_at,
    duration: row.duration,
    retryable: row.retryable,
    cancelable: row.cancelable,
    hasManualActions: row.has_manual_actions && row.can_manage,
    hasScheduledActions: row.has_scheduled_actions && row.can_manage,
    userPermissions: { updatePipeline: row.can_manage, cancelPipeline: row.can_manage },
    detailedStatus: { ...status, name: row.status.toUpperCase() },
    project: { id: convertToGraphQLId('Project', projectId), fullPath },
    user: {
      id: convertToGraphQLId('User', row.actor_id), name: row.actor_name,
      avatarUrl: `/api/v4/users/${row.actor_id}/avatar`, webPath: `/?profile=${row.actor_id}`,
    },
    stages: { nodes: stages },
    commitPath,
    commitTitle: row.commit_title,
    commit: { id: row.sha, shortId: row.sha.slice(0, 8), title: row.commit_title, webPath: commitPath },
    yamlErrors: row.config_error,
    downstream: { nodes: [], count: 0 },
  };
}

function pageInfo(info) {
  return {
    hasNextPage: info.has_next_page,
    hasPreviousPage: info.has_previous_page,
    startCursor: info.start_cursor == null ? null : String(info.start_cursor),
    endCursor: info.end_cursor == null ? null : String(info.end_cursor),
  };
}

function listParams(variables, countOnly) {
  const params = new URLSearchParams();
  for (const key of ['scope', 'ref', 'status', 'source', 'username', 'first', 'last', 'after', 'before']) {
    if (variables[key] != null) params.set(key, key === 'scope' ? variables[key].toLowerCase() : variables[key]);
  }
  if (countOnly) params.set('count_only', 'true');
  return params;
}

const mutations = {
  cancelPipelineMutation: ['pipelines', 'cancel', 'pipelineCancel'],
  retryPipelineMutation: ['pipelines', 'retry', 'pipelineRetry'],
  cancelPipelineMiniGraphJob: ['jobs', 'cancel', 'jobCancel'],
  retryPipelineMiniGraphJob: ['jobs', 'retry', 'jobRetry'],
  playPipelineMiniGraphJob: ['jobs', 'play', 'jobPlay'],
  unschedulePipelineMiniGraphJob: ['jobs', 'unschedule', 'jobUnschedule'],
  playJob: ['jobs', 'play', 'jobPlay'],
};

export function createPipelineIndexClient(project) {
  const { projectId, projectPath, username } = project;
  const ui = `/api/ui/projects/${projectId}`;
  const rest = `/api/v4/projects/${projectId}`;
  const byIid = new Map();
  let client;
  let refresh = Promise.resolve();

  const loadJobs = async (pipelineId, stage, signal) => {
    const result = await json(`${ui}/pipelines/${pipelineId}/stages`, { signal });
    return result.jobs.filter((job) => !stage || job.stage === stage).map((job) => {
      const id = convertToGraphQLId('Ci::Build', job.id);
      const detailedStatus = jobStatusDetails(job, projectPath, result.can_manage);
      if (detailedStatus.action) detailedStatus.action.id = id;
      return { id, name: job.name, detailedStatus, canPlayJob: result.can_manage && job.playable,
        manualJob: job.status === 'manual', scheduledAt: job.scheduled_at };
    });
  };

  async function execute(name, variables, signal) {
    if (name === 'getPipelines' || name === 'getAllPipelinesCount') {
      const countOnly = name === 'getAllPipelinesCount';
      const data = await json(`${ui}/pipeline-list?${listParams(variables, countOnly)}`, { signal });
      if (!countOnly) {
        for (const row of data.pipelines) byIid.set(String(row.iid), row.id);
      }
      const pipelines = countOnly ? { count: data.count } : {
        nodes: data.pipelines.map((row) => formatRow(row, project)), pageInfo: pageInfo(data.page_info),
      };
      return { project: { id: convertToGraphQLId('Project', projectId), pipelines } };
    }
    if (name === 'getPipelineStageJobs') {
      const [pipelineId, stage] = getIdFromGraphQLId(variables.id).split(':');
      return { ciPipelineStage: { id: variables.id, jobs: { nodes: await loadJobs(pipelineId, decodeURIComponent(stage), signal) } } };
    }
    if (name === 'getPipelineActions') {
      const id = byIid.get(String(variables.iid));
      if (id == null) throw new Error('Pipeline is no longer present in the list.');
      const jobs = (await loadJobs(id, null, signal)).filter((job) => job.canPlayJob).slice(0, variables.limit);
      return { project: { pipeline: { id: convertToGraphQLId('Ci::Pipeline', id), jobs: { nodes: jobs } } } };
    }
    if (name === 'setSortPreference') {
      localStorage.setItem(idPreferenceKey(username), variables.input.visibilityPipelineIdType.toLowerCase());
      return { userPreferencesUpdate: { errors: [] } };
    }
    if (mutations[name]) {
      const [resource, action, field] = mutations[name];
      try {
        const result = action === 'unschedule'
          ? await unscheduleJob(variables.id, signal)
          : await json(`${rest}/${resource}/${getIdFromGraphQLId(variables.id)}/${action}`, { method: 'POST', signal });
        // Finish the mutation before refreshing Vue Apollo's active queries.
        refresh = refresh.then(() => client.reFetchObservableQueries()).catch(console.error);
        return { [field]: { errors: [], [resource === 'jobs' ? 'job' : 'pipeline']: result } };
      } catch (error) {
        refresh = refresh.then(() => client.reFetchObservableQueries()).catch(console.error);
        return { [field]: { errors: [error.message] } };
      }
    }
    throw new Error(`Unsupported GitLab pipeline operation: ${name}`);
  }

  const link = new ApolloLink(({ operationName, variables }) => new Observable((observer) => {
    // The upstream view's visibility-controlled query polling refreshes pipeline statuses.
    if (['pipelineStatusesUpdated', 'stageJobsUpdated'].includes(operationName)) return;
    const request = new AbortController();
    execute(operationName, variables, request.signal).then((data) => {
      observer.next({ data });
      observer.complete();
    }).catch((error) => {
      if (!request.signal.aborted) observer.error(error);
    });
    return () => request.abort();
  }));
  client = new ApolloClient({
    link: ApolloLink.split(
      ({ operationName }) => operationName === 'clearRunnerCache',
      new HttpLink({ uri: '/api/graphql', credentials: 'same-origin' }),
      link,
    ),
    cache: new InMemoryCache({ addTypename: false, resultCaching: false }),
    defaultOptions: { query: { fetchPolicy: 'no-cache' }, watchQuery: { fetchPolicy: 'no-cache' }, mutate: { fetchPolicy: 'no-cache' } },
  });
  return client;
}
