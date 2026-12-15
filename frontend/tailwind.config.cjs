const gitLab = require('@gitlab/ui/tailwind.defaults');

module.exports = {
  presets: [gitLab],
  darkMode: ['variant', ['&:where(.dark *)']],
  plugins: [require('@tailwindcss/container-queries')],
  theme: {
    extend: {
      containers: { sm: '576px', md: '768px', lg: '992px', xl: '1200px' },
      backgroundColor: {
        'application-chrome': 'var(--gl-background-color-application-chrome, var(--bg))',
      },
    },
  },
  safelist: ['gl-left-0', 'gl-right-0'],
  content: {
    relative: true,
    files: ['./src/**/*.{js,vue}', './vendor/gitlab/**/*.{js,vue}', './node_modules/@gitlab/ui/src/**/*.{js,vue}', '../web/*.html', '../web/settings/profile.html', '../web/settings/ssh_keys/*.html'],
  },
  corePlugins: { container: false, preflight: false },
};
