<script>
import { GlButton, GlIcon, GlKeysetPagination } from '@gitlab/ui';
import CommitListItem from '../vendor/gitlab/projects/commits/components/commit_list_item.vue';
import HistoryBadges from './commit-history-badges.vue';
import PageSizeSelector from '../vendor/gitlab/vue_shared/components/page_size_selector.vue';
import { groupCommitsByDay } from '../vendor/gitlab/projects/commits/utils/commit_grouping.js';
import { mountRefSelector } from './ref-selector.js';
import { escapeFileUrl } from './urls.js';
import { uiLocale } from './locale.js';

const formatDate = new Intl.DateTimeFormat(uiLocale, { dateStyle: 'long', timeZone: 'UTC' });

export default {
  components: {
    CommitListItem: { extends: CommitListItem, components: { Badges: HistoryBadges } },
    GlButton, GlIcon, GlKeysetPagination, PageSizeSelector,
  },
  props: { history: { type: Object, required: true } },
  computed: {
    groups() { return groupCommitsByDay(this.history.commits); },
    segments() { return this.history.path.split('/').filter(Boolean); },
    browseFiles() { return this.repositoryPath('tree', this.history.reference, ''); },
  },
  mounted() {
    mountRefSelector(this.$refs.refMenu, {
      projectId: String(this.history.projectId),
      selected: this.history.reference,
      defaultBranch: this.history.defaultBranch,
      changed: (reference) => location.assign(this.repositoryPath('commits', reference, this.history.path)),
    });
  },
  methods: {
    repositoryPath(kind, reference, path) {
      const symbolic = reference.match(/^refs\/(heads|tags)\/(.+)$/);
      const ref = escapeFileUrl(symbolic?.[2] || reference);
      const tail = path ? `/${escapeFileUrl(path)}` : '';
      const type = symbolic ? `?ref_type=${symbolic[1]}` : '';
      return `${this.history.projectPath}/-/${kind}/${ref}${tail}${type}`;
    },
    crumb(index) { return this.repositoryPath('commits', this.history.reference, this.segments.slice(0, index + 1).join('/')); },
    formattedDate(day) {
      const date = new Date(day);
      return Number.isFinite(date.getTime()) ? formatDate.format(date) : day;
    },
    page(offset, limit = this.history.limit) {
      const url = new URL(location.href);
      url.searchParams.set('offset', String(Math.max(0, offset)));
      url.searchParams.set('limit', String(limit));
      location.assign(url.href);
    },
  },
};
</script>

<template>
  <section aria-labelledby="commit-list-heading" class="gl-py-3">
    <!-- GitLab CE CommitListApp before/actions slots. Filters and MR actions retain their own routes. -->
    <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-mb-5">
      <div ref="refMenu" data-testid="commits-ref-selector"></div>
      <nav v-if="segments.length" aria-label="Commits breadcrumb" class="commit-path-crumbs">
        <a :href="crumb(-1)">{{ history.projectName }}</a>
        <span v-for="(segment, index) in segments" :key="index">
          / <a v-if="index + 1 < segments.length" :href="crumb(index)">{{ segment }}</a>
          <span v-else aria-current="page">{{ segment }}</span>
        </span>
      </nav>
    </div>
    <header class="commit-history-heading gl-flex gl-items-center gl-flex-wrap gl-justify-between gl-gap-3">
      <h1 id="commit-list-heading" class="gl-heading-1 !gl-m-0" data-testid="page-heading">Commits</h1>
      <gl-button :href="browseFiles" data-testid="browse-files-link">Browse files</gl-button>
    </header>

    <!-- The group skeleton mirrors CommitListApp; the original commit row and children render each item. -->
    <ol v-if="groups.length" class="gl-my-5 gl-list-none gl-p-0">
      <li v-for="group in groups" :key="group.commits[0].id" class="daily-commit" data-testid="daily-commits">
        <h2 class="gl-mb-5 gl-flex gl-items-center gl-gap-3 gl-text-base @md/panel:gl-gap-5">
          <gl-icon name="commit" />
          <time class="gl-font-bold" :datetime="group.day" data-testid="daily-commits-date">{{ formattedDate(group.day) }}</time>
          <span v-if="group.isRepeatedDay" class="gl-sr-only" data-testid="repeated-day-hint">This is another group of commits from this date.</span>
        </h2>
        <ul class="daily-commits-item gl-mb-6 gl-flex gl-list-none gl-flex-col gl-gap-3 gl-p-0" data-testid="daily-commits-list">
          <commit-list-item v-for="commit in group.commits" :key="commit.id" :commit="commit" :current-path="history.path" />
        </ul>
      </li>
    </ol>
    <p v-else class="gl-mt-5 gl-text-center gl-text-subtle">No commits found</p>
    <div class="commit-history-pagination gl-mt-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <gl-keyset-pagination v-if="history.hasPrevious || history.hasNext"
        data-testid="commits-pagination" :has-previous-page="history.hasPrevious" :has-next-page="history.hasNext"
        @prev="page(history.offset - history.limit)" @next="page(history.offset + history.limit)" />
      <page-size-selector v-if="groups.length" :value="history.limit" @input="page(0, $event)" />
    </div>
  </section>
</template>
