import './gitlab-runtime.js';
import PipelineNewForm from '../vendor/gitlab/ci/pipeline_new/components/pipeline_new_form.vue';
import PipelineVariablesForm from '../vendor/gitlab/ci/pipeline_new/components/pipeline_variables_form.vue';
import { formatToShortName } from '../vendor/gitlab/ci/pipeline_new/utils/format_refs.js';
import { mount } from './mount.js';
import { visitUrl } from './urls.js';

export function mountPipelineForm(element, {
  defaultBranch, projectId, projectPath, projectRole, ref, canSetVariables, getVariablePrefill,
  createPipeline, relatedMergeRequest,
}) {
  const selected = ref || defaultBranch;
  const prefixed = /^(refs\/(heads|tags)\/)/.test(selected);
  const component = {
    extends: PipelineNewForm,
    components: {
      PipelineVariablesForm: {
        extends: PipelineVariablesForm,
        data: () => ({ prefillRequest: null }),
        beforeDestroy() { this.prefillRequest?.abort(); },
        methods: {
          async startManualPolling() {
            this.prefillRequest?.abort();
            const request = new AbortController();
            this.prefillRequest = request;
            try {
              const variables = this.refParam ? await getVariablePrefill(this.refParam, request.signal) : [];
              if (request.signal.aborted) return;
              this.ciConfigVariables = variables;
              this.populateForm();
            } catch (error) {
              if (!request.signal.aborted) this.handleQueryError(error);
            }
          },
        },
      },
    },
    data() {
      return {
        ...(prefixed ? { refValue: { shortName: formatToShortName(selected), fullName: selected } } : {}),
        relatedMergeRequest: relatedMergeRequest || null,
      };
    },
    computed: { relatedMergeRequestLoading() { return false; } },
    methods: {
      async createPipeline() {
        if (this.submitted || this.isSubmitDisabled) return;
        this.submitted = true;
        this.error = null;
        try {
          const pipeline = await createPipeline({
            ref: this.refQueryParam,
            ...(relatedMergeRequest ? { inputs: this.pipelineInputs } : {}),
            variables: this.pipelineVariables.map(({ key, value, variableType }) => ({
              key, value, variable_type: variableType.toLowerCase(),
            })),
          });
          visitUrl(pipeline.web_url);
        } catch (error) {
          this.reportError({ title: this.$options.i18n.submitErrorTitle, error: error.message });
        } finally {
          this.submitted = false;
        }
      },
    },
  };
  mount(element, component, {
    props: {
      projectId: String(projectId),
      defaultBranch,
      refParam: formatToShortName(selected),
      settingsLink: `${projectPath}?view=settings`,
      maxWarnings: 25,
    },
    provide: {
      canViewPipelineEditor: false,
      canSetPipelineVariables: canSetVariables,
      pipelineEditorPath: '',
      pipelinesPath: `${projectPath}/-/pipelines`,
      projectPath: projectPath.slice(1),
      userRole: projectRole,
    },
  });
}
