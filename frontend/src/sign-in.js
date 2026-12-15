import './gitlab-runtime.js';
import Vue from 'vue';
import setGitLabUiConfig from '@gitlab/ui/dist/config.js';
import SignInForm from '../vendor/gitlab/authentication/sign_in/components/sign_in_form.vue';
import LanguageSwitcher from '../vendor/gitlab/language_switcher/components/app.vue';
import '../vendor/gitlab/app/assets/stylesheets/page_bundles/login.scss';
import './styles/login-bloom.scss';
import brandImage from '../vendor/gitlab/app/assets/images/logo.svg';
import { __, s__ } from './locale.js';
import { mount } from './mount.js';

const brand = document.querySelector('img.brand');
if (brand && !brand.hasAttribute('src')) brand.src = brandImage;

const languages = document.querySelector('.js-language-switcher');
if (languages) {
  const locales = [{ value: 'en', text: 'English' }, { value: 'ru', text: 'Русский' }];
  const preferredLocale = locales.find(({ value }) => value === document.documentElement.lang) ?? locales[0];
  const component = {
    extends: LanguageSwitcher,
    methods: {
      async onLanguageSelected(code) {
        if (!locales.some(({ value }) => value === code)) return;
        const url = new URL('/users/sign_in', location.origin);
        url.searchParams.set('locale', code);
        if (location.pathname === url.pathname) {
          const target = new URL(location.href);
          target.searchParams.set('locale', code);
          location.assign(target.href);
          return;
        }
        try {
          const response = await fetch(url, { cache: 'no-store' });
          if (!response.ok) throw new Error(`HTTP ${response.status}`);
          location.assign(location.href);
        } catch {
          this.selected = preferredLocale.value;
          const flash = document.querySelector('[data-testid=flash-container]');
          flash.textContent = __('Could not change the language.');
        }
      },
    },
  };
  mount(languages, component, { provide: { locales, preferredLocale } });
}

const element = document.querySelector('#js-sign-in-form');
if (element) {
  setGitLabUiConfig({
    translations: {
      'GlFormPasswordInput.revealLabel': __('Reveal password'),
      'GlFormPasswordInput.hideLabel': __('Hide password'),
    },
  });

  // Adapt the hidden field metadata read by the original GitLab entrypoint.
  const railsFields = Object.fromEntries(
    [...element.querySelectorAll('input[data-js-name]')].map(({ dataset, id, name, value }) =>
      [dataset.jsName, { id, name, value }],
    ),
  );
  const component = { extends: SignInForm, methods: { __, s__ } };
  new Vue({
    el: element,
    provide: { glFeatures: {} },
    render: (create) => create(component, {
      props: {
        railsFields,
        signInPath: '/users/sign_in',
        usersSignInPathPath: '',
        passkeysSignInPath: '/users/passkeys/sign_in',
        isUnconfirmedEmail: false,
        newUserConfirmationPath: '',
        newPasswordPath: '/users/password/new',
        showCaptcha: false,
        isRememberMeEnabled: true,
        showPasskeyImmediately: true,
      },
    }),
  });
}
