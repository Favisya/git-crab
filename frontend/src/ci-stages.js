import Vue from 'vue';
import PipelineStages from '../vendor/gitlab/ci/pipeline_mini_graph/pipeline_stages.vue';
import PipelineStageDropdown from '../vendor/gitlab/ci/pipeline_mini_graph/pipeline_stage_dropdown.vue';
import JobDropdownItem from '../vendor/gitlab/ci/common/private/job_dropdown_item.vue';
import JobActionButton from '../vendor/gitlab/ci/common/private/job_action_button.vue';
import { statusDetailsFor } from './ci.js';
import csrf from './csrf.js';
import { __, s__ } from './locale.js';
import { mount } from './mount.js';

const stagePriority = [
  'running', 'pending', 'canceling', 'failed', 'canceled', 'manual',
  'warning', 'success', 'created', 'scheduled', 'skipped',
];

function actionFor({ status, playable }, id) {
  if (status === 'manual' && playable) return { id, icon: 'play', title: __('Run'), confirmationMessage: null };
  if (status === 'scheduled') return { id, icon: 'time-out', title: __('Unschedule'), confirmationMessage: null };
  if (['pending', 'running'].includes(status)) {
    return { id, icon: 'cancel', title: __('Cancel job'), confirmationMessage: null };
  }
  if (['failed', 'canceled', 'success'].includes(status)) {
    return { id, icon: 'retry', title: __('Retry job'), confirmationMessage: null };
  }
  return null;
}

export function jobStatusDetails(job, projectPath, canManage) {
  if (job.external) {
    const target = /^https?:\/\//i.test(job.target_url) ? job.target_url : null;
    const status = statusDetailsFor(job.status, target);
    if (job.description) status.label = job.description;
    return status;
  }
  const id = String(job.id);
  const status = statusDetailsFor(job.status, `${projectPath}/-/jobs/${id}`);
  if (canManage) {
    status.action = actionFor(job, id);
  } else if (job.status === 'manual') {
    status.label = 'manual play action (not allowed)';
  }
  return status;
}

export async function unscheduleJob(id, signal) {
  const response = await fetch('/api/graphql', {
    method: 'POST', signal,
    headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf.token },
    body: JSON.stringify({
      query: 'mutation($id: CiBuildID!) { jobUnschedule(input: { id: $id }) { job { id } errors } }',
      variables: { id },
    }),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const { data, errors } = await response.json();
  const result = data?.jobUnschedule;
  const message = errors?.[0]?.message ?? result?.errors?.[0];
  if (message || !result?.job) throw new Error(message ?? __('There was a problem unscheduling the job.'));
  return result.job;
}

function stagesFrom({ jobs, can_manage: canManage }, projectPath) {
  const grouped = new Map();
  for (const job of jobs) {
    if (!grouped.has(job.stage)) grouped.set(job.stage, { jobs: [], states: new Set() });
    const group = grouped.get(job.stage);
    group.states.add(job.status === 'failed' && job.allow_failure ? 'warning' : job.status);
    const id = String(job.id);
    const detailedStatus = jobStatusDetails(job, projectPath, canManage);
    group.jobs.push({ id, name: job.name, detailedStatus, scheduledAt: job.scheduled_at });
  }
  return [...grouped].map(([name, group]) => {
    const status = stagePriority.find((value) => group.states.has(value)) ?? 'created';
    return { name, id: name, jobs: group.jobs, detailedStatus: statusDetailsFor(status) };
  });
}

function stageComponent(runAction, onError) {
  const ActionButton = {
    extends: JobActionButton,
    methods: {
      async executeJobAction() {
        this.isLoading = true;
        try {
          if (this.actionType === 'time-out') await unscheduleJob(`gid://gitlab/Ci::Build/${this.jobId}`);
          else await runAction(this.jobId, this.actionType);
          this.$emit('job-action-executed');
        } catch (error) {
          onError(error);
        } finally {
          this.isLoading = false;
        }
      },
    },
  };
  return {
    extends: PipelineStages,
    components: {
      PipelineStageDropdown: {
        extends: PipelineStageDropdown,
        components: {
          JobDropdownItem: {
            extends: JobDropdownItem,
            components: { JobActionButton: ActionButton },
          },
        },
        computed: { isLoading() { return false; } },
        watch: {
          'stage.jobs': {
            immediate: true,
            handler(jobs) { this.stageJobs = jobs; },
          },
        },
        methods: { __, s__ },
      },
    },
  };
}

export async function mountPipelineStages(element, { projectPath, load, runAction, onRefresh, onError }) {
  const state = Vue.observable({ stages: [] });
  let sequence = 0;
  const refresh = async (afterAction) => {
    const request = ++sequence;
    const snapshot = await load();
    if (request !== sequence) return;
    state.stages = stagesFrom(snapshot, projectPath);
    if (afterAction) await onRefresh(snapshot.status);
  };
  await refresh(false);
  const Stages = stageComponent(runAction, onError);
  mount(element, {
    render(create) {
      return create(Stages, {
        props: { stages: state.stages },
        on: {
          'job-action-executed': () => refresh(true).catch(onError),
          'mini-graph-stage-click': () => refresh(false).catch(onError),
        },
      });
    },
  });
}
