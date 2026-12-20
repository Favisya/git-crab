ALTER TABLE work_item_user_preferences
    ADD COLUMN mr_dashboard_role_based boolean NOT NULL DEFAULT false,
    ADD COLUMN mr_dashboard_show_drafts boolean NOT NULL DEFAULT true;

ALTER TABLE user_callout_dismissals
    DROP CONSTRAINT user_callout_dismissals_feature_name_check,
    ADD CONSTRAINT user_callout_dismissals_feature_name_check CHECK (feature_name IN (
        'inline_blame_popover', 'file_tree_browser_popover', 'use_gitlab_locally_homepage_widget',
        'merge_request_dashboard_display_preferences_popover', 'merge_request_dashboard_show_drafts'
    ));
