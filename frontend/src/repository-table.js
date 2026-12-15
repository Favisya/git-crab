import Vue from 'vue';
import TableIndex from '../vendor/gitlab/repository/components/table/index.vue';
import TableRow from '../vendor/gitlab/repository/components/table/row.vue';
import ParentRow from '../vendor/gitlab/repository/components/table/parent_row.vue';
import TableHeader from '../vendor/gitlab/repository/components/table/header.vue';
import { TREE_PAGE_SIZE } from '../vendor/gitlab/repository/constants.js';
import { mount } from './mount.js';
import { __, s__ } from './locale.js';
import { visitUrl } from './urls.js';
import '../vendor/gitlab/app/assets/stylesheets/page_bundles/tree.scss';

// Forge's repository URLs perform full navigation and preserve the exact Git ref type.
const RouterLink = {
  functional: true,
  props: { to: String },
  render(create, { data, props, children }) {
    return create(props.to ? 'a' : 'span', {
      ...data, attrs: { ...data.attrs, href: props.to || undefined },
    }, children);
  },
};

const Labels = { methods: { __, s__ } };

function tableComponent({ repoPath, ref, viewUrl, entries }) {
  return {
    extends: TableIndex,
    mixins: [Labels],
    components: {
      TableHeader: { extends: TableHeader, mixins: [Labels] },
      ParentRow: {
        extends: ParentRow,
        mixins: [Labels],
        components: { RouterLink },
        computed: {
          parentRoute() { return viewUrl(this.path.split('/').slice(0, -1).join('/'), false); },
        },
        methods: { clickRow() { visitUrl(this.parentRoute); } },
      },
      TableRow: {
        extends: TableRow,
        components: { RouterLink },
        computed: {
          routerLinkTo() {
            const entry = entries[this.rowNumber];
            return entry?.browseable ? viewUrl(this.path, this.isBlob) : null;
          },
        },
        // Stock preloads the Apollo cache on hover. Navigation here owns a different page lifecycle.
        methods: { handlePreload() {} },
      },
    },
    data: () => ({ projectPath: repoPath, ref }),
    methods: { generateRowNumber(entry) { return entry.rowNumber; } },
  };
}

function tableEntries(entries) {
  const groups = { trees: [], submodules: [], blobs: [] };
  for (const entry of entries) {
    const group = { tree: 'trees', commit: 'submodules', blob: 'blobs' }[entry.type];
    groups[group].push(entry);
  }
  return groups;
}

export function mountRepositoryTable(element, { tree, path, repoPath, ref, viewUrl, loadCommit, onError }) {
  const entries = tree.entries.map(({ kind, id, name, ...entry }, rowNumber) => ({
    ...entry,
    id,
    name,
    sha: id,
    type: kind,
    flatPath: path ? `${path}/${name}` : name,
    rowNumber,
  }));
  const pending = [];
  const commits = Vue.observable([]);
  let active = 0;

  async function hydrate() {
    if (active >= 2 || !pending.length) return;
    active++;
    try {
      while (pending.length) {
        const { flatPath } = pending.shift();
        try {
          const [commit] = await loadCommit(flatPath);
          if (commit) {
            commits.push({
              filePath: flatPath,
              titleHtml: commit.title || commit.id.slice(0, 8),
              message: commit.title,
              committedDate: commit.committed_date || commit.date,
              commitPath: `${repoPath}/-/commit/${commit.id}`,
            });
          }
        } catch (error) {
          onError(error);
        }
      }
    } finally {
      active--;
    }
  }

  const component = tableComponent({ repoPath, ref, viewUrl, entries });
  let limit = TREE_PAGE_SIZE;
  const Table = {
    data: () => ({ rows: tableEntries(entries.slice(0, limit)) }),
    methods: {
      showMore() {
        limit += TREE_PAGE_SIZE;
        this.rows = tableEntries(entries.slice(0, limit));
      },
      rowAppeared(rowNumber) {
        const entry = entries[rowNumber];
        if (entry.browseable || entry.type === 'commit') {
          pending.push(entry);
          hydrate();
        }
      },
    },
    render(create) {
      return create(component, {
        props: { commits, path, entries: this.rows, isLoading: false, hasMore: entries.length > limit, loadingPath: null },
        on: { 'show-more': this.showMore, 'row-appear': this.rowAppeared },
      });
    },
  };
  window.gon ??= {};
  window.gon.sprite_file_icons = '/assets/repository/file-icons.svg';
  mount(element, Table, { provide: { refType: null } });
}
