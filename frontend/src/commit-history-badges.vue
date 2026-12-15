<script>
import { GlButton } from '@gitlab/ui';
import CommitListItemBadges from '../vendor/gitlab/projects/commits/components/commit_list_item_badges.vue';

const messages = {
  verified: 'Verified SSH signature',
  unverified: 'Invalid SSH signature',
  unknown_key: 'Signing key is not registered',
  other_user: 'Committer email does not match the key owner',
};

export default {
  components: { CommitListItemBadges, GlButton },
  inject: ['projectId'],
  props: { commit: { type: Object, required: true } },
  data() { return { checking: false, result: '', failed: false }; },
  methods: {
    async verify() {
      if (this.checking) return;
      this.checking = true;
      this.failed = false;
      try {
        const path = `/api/v4/projects/${this.projectId}/repository/commits/${this.commit.sha}/signature`;
        const response = await fetch(path, { cache: 'no-store' });
        if (response.status === 404) this.result = 'No signature found.';
        else if (response.status === 501) this.result = 'This signature type is not supported.';
        else {
          if (!response.ok) throw new Error(`HTTP ${response.status}`);
          const signature = await response.json();
          const label = messages[signature.verification_status] || 'Unknown signature status';
          this.result = signature.key?.title ? `${label} · ${signature.key.title}` : label;
        }
      } catch {
        this.failed = true;
        this.result = 'Could not verify the commit signature.';
      } finally {
        this.checking = false;
      }
    },
  },
};
</script>

<template>
  <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
    <commit-list-item-badges :commit="commit" />
    <gl-button v-if="!result || failed" icon="shield" size="small" category="tertiary"
      title="Verify commit signature" aria-label="Verify commit signature" data-testid="verify-commit-signature"
      :loading="checking" @click.stop="verify" />
    <span v-if="result" class="gl-text-sm" role="status" data-testid="commit-signature-result">{{ result }}</span>
  </div>
</template>
