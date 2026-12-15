import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import vue2 from '@vitejs/plugin-vue2';
import { dependencyNotices } from './dependency-notices.js';

const local = (path) => fileURLToPath(new URL(path, import.meta.url));

const railsImports = {
  name: 'gitlab-rails-imports',
  enforce: 'pre',
  resolveId(source, importer) {
    if (source === '../locale' && importer?.endsWith('/vue_shared/translate.js')) {
      return local('./src/locale.js');
    }
    if (source === '../constants' && importer?.endsWith('/components/file_icon.vue')) {
      return local('./src/file-mode.js');
    }
    if (source === '../utils' && importer?.endsWith('/super_sidebar/components/nav_item.vue')) {
      return local('./src/sidebar-utils.js');
    }
    if (source === './common_utils' && importer?.endsWith('/lib/utils/dom_utils.js')) {
      return local('./src/ref-utilities.js');
    }
    if (source === '~/ci/common/pipeline_inputs/pipeline_inputs_form.vue') {
      return importer?.endsWith('/ci/pipeline_schedules/components/pipeline_schedules_form.vue')
        ? local('./vendor/gitlab/ci/common/pipeline_inputs/pipeline_inputs_form.vue')
        : local('./src/pipeline-form-support.js');
    }
    if (source.startsWith('~/') && importer?.includes('/vendor/gitlab/')) {
      return this.resolve(local(`./vendor/gitlab/${source.slice(2)}`), importer, { skipSelf: true });
    }
  },
  transform(source, id) {
    if (!id.endsWith('.graphql')) return;
    const dependencies = [...source.matchAll(/^\s*#import\s+"([^"]+)"/gm)];
    const imports = dependencies.map(([, path], index) => `import fragment${index} from ${JSON.stringify(path)};`);
    const fragments = dependencies.map((_, index) => `...fragment${index}.definitions`);
    return { code: `import gql from 'graphql-tag';
${imports.join('\n')}
const query = gql(${JSON.stringify(source)});
query.definitions = [...new Set([...query.definitions${fragments.length ? `,${fragments.join(',')}` : ''}])];
export default query;`, map: null };
  },
};

export default defineConfig({
  base: '/assets/gitlab-ui/',
  publicDir: false,
  plugins: [railsImports, vue2(), dependencyNotices()],
  css: {
    preprocessorOptions: {
      scss: { loadPaths: [local('./src/styles')], quietDeps: true, silenceDeprecations: ['import'] },
    },
  },
  resolve: {
    alias: {
      '~/lib/utils/url_utility': local('./src/urls.js'),
      '~/lib/utils/csrf': local('./src/csrf.js'),
      '~/helpers/event_hub_factory': local('./vendor/gitlab/helpers/event_hub_factory.js'),
      '~/helpers/help_page_helper': local('./vendor/gitlab/helpers/help_page_helper.js'),
      '~/locale': local('./src/locale.js'),
      '~/api': local('./src/ref-api.js'),
      '~/lib/utils/vue3compat/gl_slots_mixin': local('./vendor/gitlab/lib/utils/vue3compat/gl_slots_mixin.js'),
      '~/vue_shared/components/simple_copy_button.vue': local('./vendor/gitlab/vue_shared/components/simple_copy_button.vue'),
      '~/vue_shared/utils/tooltips': local('./vendor/gitlab/vue_shared/utils/tooltips.js'),
      '~/lib/utils/copy_to_clipboard': local('./vendor/gitlab/lib/utils/copy_to_clipboard.js'),
      '~/behaviors/copy_to_clipboard': local('./src/clipboard-ui.js'),
      '~/tracking': local('./src/tracking.js'),
      '~/behaviors/shortcuts/keybindings': local('./src/keybindings.js'),
      '~/behaviors/shortcuts/shortcuts_disabled': local('./src/keybindings.js'),
      '~/captcha/init_recaptcha_script': local('./src/sign-in-services.js'),
      '~/sentry/sentry_browser_wrapper': local('./src/sign-in-services.js'),
      '~/lib/utils/axios_utils': local('./src/sign-in-services.js'),
      '~/vue_shared/mixins/gl_feature_flags_mixin': local('./vendor/gitlab/vue_shared/mixins/gl_feature_flags_mixin.js'),
      '@gitlab/ui/src/utils': local('./node_modules/@gitlab/ui/dist/utils.js'),
      '~/vue_shared/plugins/global_toast': local('./src/toast.js'),
      '~/vue_shared/components/badges/protected_badge.vue': local('./vendor/gitlab/vue_shared/components/badges/protected_badge.vue'),
      '~/lib/utils/vue3compat/gl_listeners_mixin': local('./vendor/gitlab/lib/utils/vue3compat/gl_listeners_mixin.js'),
      '~/lib/utils/constants': local('./src/ref-utilities.js'),
      '~/lib/utils/common_utils': local('./src/ref-utilities.js'),
      '~/lib/utils/http_status': local('./src/ref-utilities.js'),
      '~/lib/graphql': local('./src/ci-services.js'),
      '~/lib/utils/text_utility': local('./src/ci-services.js'),
      '~/ci/utils': local('./src/ci-services.js'),
      '~/ci/constants': local('./vendor/gitlab/ci/constants.js'),
      '~/ci/common/private': local('./vendor/gitlab/ci/common/private'),
      '~/ci/pipeline_details/utils/parsing_utils': local('./src/pipeline-index-utils.js'),
      '~/ci/pipeline_details/utils': local('./src/pipeline-index-utils.js'),
      '~/ci/pipeline_details/graph/utils': local('./src/pipeline-index-utils.js'),
      '~/graphql_shared/utils': local('./src/pipeline-index-utils.js'),
      '~/layout_nav': local('./src/pipeline-index-utils.js'),
      '~/lazy_loader': local('./src/pipeline-index-utils.js'),
      '~/lib/utils/confirm_via_gl_modal/confirm_via_gl_modal': local('./src/pipeline-index-utils.js'),
      '~/duo_agent_platform/constants': local('./src/pipeline-index-utils.js'),
      '~/ci/pipelines_page/components/failure_widget/pipeline_failed_jobs_widget.vue': local('./src/pipeline-form-support.js'),
      '~/ci/mixins/delayed_job_mixin': local('./vendor/gitlab/ci/mixins/delayed_job_mixin.js'),
      '~/ci/pipeline_mini_graph/graphql': local('./vendor/gitlab/ci/pipeline_mini_graph/graphql'),
      '~/ci/common/pipeline_inputs/utils': local('./src/pipeline-form-support.js'),
      'ee_component/vue_shared/components/pipeline_account_verification_alert.vue': local('./src/pipeline-form-support.js'),
      'ee_component/ai/shared/widgets/duo_workflow_action.vue': local('./src/pipeline-form-support.js'),
      'ee_else_ce/ci/pipelines_page/tokens/constants': local('./vendor/gitlab/ci/pipelines_page/tokens/constants.js'),
      '~/vue_shared/components/markdown/non_gfm_markdown.vue': local('./src/pipeline-variable-description.js'),
      '~/vue_shared/components/ref/components/ref_selector.vue': local('./vendor/gitlab/vue_shared/components/ref/components/ref_selector.vue'),
      '~/vue_shared/components/ref/constants': local('./vendor/gitlab/vue_shared/components/ref/constants.js'),
      '~/vue_shared/components/ci_icon/ci_icon.vue': local('./vendor/gitlab/vue_shared/components/ci_icon/ci_icon.vue'),
      '~/alert': local('./src/ci-services.js'),
      '~/issues/constants': local('./src/issuable-constants.js'),
      '~/work_items/constants': local('./src/issuable-constants.js'),
      '~/super_sidebar/constants': local('./vendor/gitlab/super_sidebar/constants.js'),
      '~/lib/utils/lazy_render_utils': local('./vendor/gitlab/lib/utils/lazy_render_utils.js'),
      '~/lib/utils/datetime_utility': local('./src/commit-datetime.js'),
      '~/lib/utils/datetime/locale_dateformat': local('./src/commit-datetime.js'),
      '~/lib/utils/scroll_utils': local('./src/schedule-ui-services.js'),
      '~/constants': local('./src/schedule-ui-services.js'),
      '~/repository/constants': local('./vendor/gitlab/repository/constants.js'),
      '~/vue_shared/components/file_icon.vue': local('./vendor/gitlab/vue_shared/components/file_icon.vue'),
      '~/vue_shared/components/time_ago_tooltip.vue': local('./vendor/gitlab/vue_shared/components/time_ago_tooltip.vue'),
      '~/vue_shared/directives/safe_html': local('./src/plain-text.js'),
      '~/lib/dompurify': local('./src/commit-history-services.js'),
      'ee_component/commit/components/agent_session_badge.vue': local('./vendor/gitlab/vue_shared/components/empty_component.js'),
      'ee_else_ce/commit/constants': local('./vendor/gitlab/commit/constants.js'),
      '~/access_tokens/index': local('./src/ssh-key-expiry.js'),
      'ee_component/vue_shared/components/access_tokens/max_expiration_date_message.vue': local('./vendor/gitlab/vue_shared/components/empty_component.js'),
      'shared_queries/repository': local('./vendor/gitlab/app/graphql/queries/repository'),
      blooms: local('./vendor/gitlab/app/assets/images/blooms'),
      'images/no_avatar.png': local('./vendor/gitlab/app/assets/images/no_avatar.png'),
    },
  },
  build: {
    outDir: local('../web/gitlab-ui'),
    emptyOutDir: true,
    assetsInlineLimit: 0,
    cssCodeSplit: false,
    rollupOptions: {
      input: {
        refs: local('./src/refs.js'),
        'sign-in': local('./src/sign-in.js'),
        repository: local('./src/repository.js'),
        wiki: local('./src/wiki.js'),
        ci: local('./src/ci.js'),
        issuable: local('./src/issuable.js'),
        sidebar: local('./src/sidebar.js'),
        'pipeline-new': local('./src/pipeline-new.js'),
        'pipeline-list': local('./src/pipeline-list.js'),
        'pipeline-schedules': local('./src/pipeline-schedules.js'),
        'ssh-keys': local('./src/ssh-keys.js'),
        'profile-settings': local('./src/profile-settings.js'),
        'commit-history': local('./src/commit-history.js'),
      },
      preserveEntrySignatures: 'strict',
      output: {
        entryFileNames: '[name].js',
        chunkFileNames: '[name]-[hash].js',
        assetFileNames: '[name][extname]',
      },
    },
  },
});
