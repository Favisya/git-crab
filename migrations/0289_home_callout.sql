ALTER TABLE user_callout_dismissals
    DROP CONSTRAINT user_callout_dismissals_feature_name_check,
    ADD CONSTRAINT user_callout_dismissals_feature_name_check CHECK (feature_name IN (
        'inline_blame_popover', 'file_tree_browser_popover', 'use_gitlab_locally_homepage_widget'
    ));
