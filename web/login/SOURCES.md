# Authentication pages

GitCrab serves the original GitLab FOSS CE 19.6.2 JavaScript, styles and illustrations from the [embedded distribution](../../docs/ce-assets.md). The upstream revision is `1d622aeef067af01274e9569ac3760c8c15c7e1d`. Copyright GitLab Inc. See the [upstream license](../../docs/GitLab-LICENSE).

The templates adapt the rendered HTML of these upstream Haml views for the Rust server.

| GitCrab template | GitLab CE source under `app/views/` |
| --- | --- |
| `../login.html` | `layouts/devise`, `layouts/_flash`, `devise/shared/_footer` |
| `password-form.html` | `devise/sessions/new` |
| `signup-*.html` | `devise/registrations/new`, `_signup_box_form`, `_password_input` |
| `request-password.html`, `reset-password.html` | `devise/passwords/new`, `edit` |
| `unlock-form.html` | `devise/unlocks/new` |
| `../settings/active_sessions.html` | `user_settings/active_sessions/index`, `_active_session` |
| `../settings/preferences.html` | `profiles/preferences/show`, `tabs/_editing`, `tabs/_localization` |
| `../settings/new_passkey.html`, `../settings/passkeys.html` | `profiles/passkeys/new`, `profiles/two_factor_auths/_passkeys` |
| `../settings/two_factor_*.html` | `profiles/two_factor_auths/show`, `_otp_registration`, `_recovery_codes`, `_configure_later_button` |

The Rust handlers set the locale, form limits and page data and enforce GitCrab permissions. The registration page supports approval and trial mode. Password recovery uses the primary email address. GitCrab supports passkey sign-in and time-based one-time passwords for the second factor.
