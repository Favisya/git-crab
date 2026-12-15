# Исходники GitLab

Эталон поведения — GitLab FOSS CE 19.6.2, коммит `1d622aeef067af01274e9569ac3760c8c15c7e1d`. Ревизия закреплена в проверках REST-схем и GitLab QA. [Исходное дерево](https://gitlab.com/gitlab-org/gitlab-foss/-/tree/1d622aeef067af01274e9569ac3760c8c15c7e1d) · [Лицензия GitLab FOSS](GitLab-LICENSE) · [Проверки совместимости](../tests/compat/README.md)

- Происхождение компонентов интерфейса и сборка. [Компоненты фронтенда](../frontend/README.md) · [GitLab LICENSE для этих исходников](../frontend/vendor/gitlab/LICENSE) · [Уведомления из сборки](../web/gitlab-ui/THIRD_PARTY.txt)
- Встроенные CI-шаблоны из `lib/gitlab/ci/templates` входят в архив с исходной лицензией. Пересоберите его командой `scripts/generate-ce-ci-templates.sh /path/to/gitlab-foss`. Нужны Bash, Git, tar, Info-ZIP (`zip`), GNU Findutils и GNU Coreutils. [Архив](../src/ci/ce-ci-templates.zip) · [Скрипт сборки](../scripts/generate-ce-ci-templates.sh)
- Происхождение встроенных шаблонов API проектов и их отдельные уведомления. [Шаблоны](../src/v4/templates/SOURCES.md)
- Ссылки на код CE, который использовали при проектировании отдельных сценариев Forge. [Записи на коммите 415c94b](https://github.com/git-rust/git-rust/blob/415c94b75fdfb4f068887ecccadebe9810dafadf/docs/upstream.md)

## Исходные страницы персональных токенов

Forge может обслуживать страницы списка и создания PAT на оригинальных скриптах GitLab CE 19.6.2. Соберите пакет из запущенного контейнера закреплённой версии и распакуйте его в каталог, доступный Forge.

```sh
bash scripts/prepare-stock-ce-assets.sh gitlab-ce ce-profile-assets.tar.gz profile
mkdir ce-profile-assets
tar -xzf ce-profile-assets.tar.gz -C ce-profile-assets
export FORGE_STOCK_ASSETS_DIR="$PWD/ce-profile-assets"
```

Перезапустите Forge и откройте `/-/user_settings/personal_access_tokens`. Скрипты читают данные и вызывают операции PAT через Forge. Пакет также включает исходные ресурсы Blob. [Контрольные суммы](../scripts/ce-19.6.2-profile-assets.json) · [Скрипт подготовки](../scripts/prepare-stock-ce-assets.sh)
