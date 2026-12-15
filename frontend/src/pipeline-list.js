import './gitlab-runtime.js';
import './styles/pipeline-list.scss';
import Vue from 'vue';
import VueApollo from 'vue-apollo';
import PipelinesApp from '../vendor/gitlab/ci/pipelines_page/pipelines_app.vue';
import { mount } from './mount.js';
import { createPipelineIndexClient, pipelineIdPreference } from './pipeline-index-transport.js';
import { queryToObject } from './urls.js';

Vue.use(VueApollo);

export async function mountPipelineList(element, { projectId, projectPath, defaultBranch, canCreate, username }) {
  const configuration = await fetch(`/api/ui/projects/${projectId}/pipeline-list/configuration`);
  if (!configuration.ok) throw new Error(`Could not load CI configuration (HTTP ${configuration.status}).`);
  const { has_ci: hasGitlabCi, can_clear_cache: canClearCache } = await configuration.json();
  const fullPath = projectPath.slice(1).split('/').map(decodeURIComponent).join('/');
  window.gon.current_user_id = username;
  const defaultClient = createPipelineIndexClient({ projectId, projectPath, fullPath, username });
  const apolloProvider = new VueApollo({ defaultClient });
  mount(element, PipelinesApp, {
    apolloProvider,
    provide: {
      fullPath,
      projectId,
      defaultBranchName: defaultBranch,
      canCreatePipeline: canCreate,
      newPipelinePath: canCreate ? `${projectPath}/-/pipelines/new` : '',
      resetCachePath: canClearCache ? projectPath + '/-/settings/ci_cd/reset_cache' : '',
      hasGitlabCi,
      pipelineEditorPath: '',
      pipelineSchedulesPath: `${projectPath}/-/pipeline_schedules`,
      pipelinesAnalyticsPath: '',
      suggestedCiTemplates: [],
    },
    props: {
      params: queryToObject(location.search, { preservePlusForKeys: ['ref'] }),
      defaultVisibilityPipelineIdType: pipelineIdPreference(username),
    },
  });
}
