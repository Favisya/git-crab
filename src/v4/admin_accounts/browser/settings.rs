use serde_json::Value;

pub(super) fn general(row: &Value, csrf: &str) -> String {
    let number = |key: &str, label: &str, min: i32, max: i32| {
        format!(
            r#"<div class="form-group">
<label class="label-bold" for="application_setting_{key}">{label}</label>
<input class="form-control gl-form-input" id="application_setting_{key}" name="application_setting[{key}]" type="number" min="{min}" max="{max}" value="{}" required>
</div>"#,
            row[key]
        )
    };
    let checkbox = |key: &str, label: &str| {
        let checked = if row[key] == true { " checked" } else { "" };
        format!(
            r#"<div class="form-group"><div class="gl-form-checkbox custom-control custom-checkbox">
<input type="hidden" name="application_setting[{key}]" value="0">
<input class="custom-control-input" type="checkbox" value="1"{checked} name="application_setting[{key}]" id="application_setting_{key}">
<label class="custom-control-label" for="application_setting_{key}"><span>{label}</span></label>
</div></div>"#
        )
    };
    let mut limits = number(
        "default_projects_limit",
        "Default projects limit",
        0,
        i32::MAX,
    );
    limits.push_str(&checkbox(
        "can_create_group",
        "Allow new users to create top-level groups",
    ));
    limits.push_str(&checkbox(
        "top_level_group_creation_enabled",
        "Allow top-level group creation through the API",
    ));
    // GitCrab currently provisions regular users by default. Display this CE setting read-only.
    limits.push_str(r#"<div class="form-group"><div class="gl-form-checkbox custom-control custom-checkbox">
<input class="custom-control-input" type="checkbox" disabled id="application_setting_user_default_external">
<label class="custom-control-label" for="application_setting_user_default_external"><span>New users set to external</span></label></div></div>"#);
    let mut signup = checkbox("signup_enabled", "Sign-up enabled");
    signup.push_str(&number(
        "minimum_password_length",
        "Minimum password length",
        8,
        128,
    ));
    let deletion = number(
        "deletion_adjourned_period",
        "Deletion protection period (days)",
        1,
        90,
    );
    let mut sections = String::new();
    for (id, test, title, description, fields) in [
        (
            "account-settings",
            "account-and-limit-settings-content",
            "Account and limit",
            "Set project and group creation limits for new users.",
            limits,
        ),
        (
            "signup-settings",
            "sign-up-restrictions-settings-content",
            "Sign-up restrictions",
            "Configure sign-up restrictions and password requirements.",
            signup,
        ),
        (
            "deletion-protection-settings",
            "deletion-protection-settings-content",
            "Deletion protection",
            "Set how long projects and groups are retained before permanent deletion.",
            deletion,
        ),
    ] {
        sections.push_str(&format!(
            include_str!("../../../../web/admin/settings_section.html"),
            id = id,
            test = test,
            title = title,
            description = description,
            fields = fields,
            csrf = csrf
        ));
    }
    format!(
        include_str!("../../../../web/admin/settings.html"),
        sections = sections
    )
}
