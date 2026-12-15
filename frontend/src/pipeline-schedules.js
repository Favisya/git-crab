import './gitlab-runtime.js';
import Vue from 'vue';
import VueApollo from 'vue-apollo';
import { ApolloClient, HttpLink, InMemoryCache } from '@apollo/client/core';
import { GlToastMixin } from '@gitlab/ui';
import PipelineSchedules from '../vendor/gitlab/ci/pipeline_schedules/components/pipeline_schedules.vue';
import PipelineSchedulesForm from '../vendor/gitlab/ci/pipeline_schedules/components/pipeline_schedules_form.vue';
import { mount } from './mount.js';

Vue.use(VueApollo);

const scheduleQuery = { ...PipelineSchedules.apollo.schedules };
// Mutations refetch through the original component. Rust has no Action Cable subscription.
delete scheduleQuery.result;
const ScheduleList = {
  ...PipelineSchedules,
  mixins: [...PipelineSchedules.mixins, GlToastMixin],
  apollo: { schedules: scheduleQuery },
  methods: {
    ...PipelineSchedules.methods,
    async playPipelineSchedule(id) {
      await PipelineSchedules.methods.playPipelineSchedule.call(this, id);
      if (this.playSuccess) await this.$apollo.queries.schedules.refetch();
    },
  },
};

const element = document.querySelector('[data-pipeline-schedules]');
if (element) {
  const options = JSON.parse(element.dataset.pipelineSchedules);
  const { mode, ...settings } = options;
  const apolloProvider = new VueApollo({
    defaultClient: new ApolloClient({
      link: new HttpLink({ uri: '/api/graphql', credentials: 'same-origin' }),
      cache: new InMemoryCache(),
    }),
  });
  if (mode === 'index') mount(element, ScheduleList, { apolloProvider, provide: settings });
  else {
    const { timezoneData, canSetPipelineVariables, scheduleId, ...provide } = settings;
    mount(element, PipelineSchedulesForm, {
      apolloProvider,
      provide,
      props: { timezoneData, canSetPipelineVariables, scheduleId, editing: mode === 'edit' },
    });
  }
}
