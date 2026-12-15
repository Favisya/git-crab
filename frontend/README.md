# Компоненты интерфейса Forge

Адаптеры в `frontend/` подключают исходные компоненты GitLab FOSS CE 19.6.2 к API Forge. Они используются, например, на входе, в дереве репозитория и в формах веток и пайплайнов. Сборка Forge читает готовые файлы из `web/gitlab-ui/`. Полный веб-интерфейс с Rails запускается отдельной конфигурацией. [Стенд CE](../docs/ce-web.md)

Для изменения компонентов нужны Node.js 22.12 или новее и npm. Соберите ресурсы из корня репозитория.

```sh
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run build
node frontend/verify_sources.mjs /path/to/gitlab-foss
```

Команда сверяет байты перенесённых файлов и лицензии с закреплённым коммитом GitLab CE. Проверяйте изменённый сценарий в браузере на обеих системах. [GitLab LICENSE](vendor/gitlab/LICENSE) · [Уведомления для собранных ресурсов](../web/gitlab-ui/THIRD_PARTY.txt) · [Запуск браузерных сравнений](../tests/visual/README.md)

For a native installation, follow [the complete browser package recipe](../docs/ce-assets.md). The examples below select subsets for development.

## Исходные ассеты страницы файла CE

Для проверки исходной страницы Blob используйте локальный пакет GitLab FOSS CE 19.6.2, коммит `1d622aeef067af01274e9569ac3760c8c15c7e1d`. Скрипт читает 60 файлов из уже запущенного контейнера образа `gitlab/gitlab-ce@sha256:926ff73d53698c1e3724e65a8be5cc980bd18104f87db6d8d461c6f7a84d7bba`. Он сверяет digest образа, версию Omnibus и контрольные суммы файлов. Архив включает лицензии FOSS и Omnibus и исходные манифесты зависимостей.

```sh
bash scripts/prepare-stock-ce-assets.sh "$CE_ASSET_CONTAINER" ce-blob-assets.tar.gz
mkdir /srv/forge/ce-blob-assets
tar -xzf ce-blob-assets.tar.gz -C /srv/forge/ce-blob-assets
export FORGE_STOCK_ASSETS_DIR=/srv/forge/ce-blob-assets
forge-server serve
```

Запуск с заданным каталогом проверяет манифест и байты всех файлов перед открытием HTTP. Forge выдаёт только перечисленные URL `/assets/...` с собственным origin. Это набор для холодного открытия обычного README в rich и plain, включая переключение режима и worker подсветки Markdown с YAML и XML. Дополнительные режимы просмотра и редакторы могут запрашивать другие чанки. Оставьте каталог недоступным для записи процессу Forge. Без `FORGE_STOCK_ASSETS_DIR` сервер использует обычную конфигурацию ассетов.

Флаг `--repository` добавляет к пакету исходные компоненты дерева, просмотра текстовых файлов и чанки подсветки. Forge использует этот пакет на прямых ссылках на дерево и UTF-8-файлы до 512 КиБ. Дерево получает содержимое через GraphQL, строки последних коммитов через `logs_tree`. Пакет страницы README по-прежнему можно подготовить без флага.

```sh
bash scripts/prepare-stock-ce-assets.sh --repository "$CE_ASSET_CONTAINER" ce-repository-assets.tar.gz
```

## Исходные ассеты главной страницы проекта

Для главной страницы проекта соберите расширенный пакет из того же контейнера. Он включает ресурсы Blob, JS и CSS страницы проекта и 78 пакетов локализации. Манифесты Rspack и Sprockets остаются в архиве для сверки путей. Используйте отдельный каталог для этого пакета.

```sh
bash scripts/prepare-stock-ce-assets.sh --project "$CE_ASSET_CONTAINER" ce-project-assets.tar.gz
mkdir /srv/forge/ce-project-assets
tar -xzf ce-project-assets.tar.gz -C /srv/forge/ce-project-assets
export FORGE_STOCK_ASSETS_DIR=/srv/forge/ce-project-assets
export FORGE_GRAVATAR_ENABLED=false
forge-server serve
```

Forge отдаёт исходный чанк `pages.projects.show` и подключает его к разрешённым данным проекта из локального Git и PostgreSQL. `FORGE_GRAVATAR_ENABLED=false` отключает внешние аватары авторов коммитов в GraphQL и списке последних коммитов. [Проверка холодной загрузки](../tests/visual/README.md#контракты-страниц-ce) · [Результаты сверки](../docs/quality/ce-frontend-owners.md)

После штатной production-сборки из закреплённого FOSS сравните её каталог `public/assets` с распакованным пакетом `--project`. Python 3.11 или новее сверит отпечатки ассетов, пути Sprockets, чанки Rspack и порядок загрузки на страницах проекта и файла. Выполните проверку для каждого независимого результата сборки.

```sh
python3 scripts/verify-stock-ce-build.py /srv/forge/ce-project-assets /path/to/gitlab-foss/public/assets
```

Совместите `--repository --project`, чтобы использовать исходные страницы проекта, дерева и текстового файла со штатной навигацией в одном процессе Forge. Пакет включает ассеты истории, веток, тегов, настроек профиля и списков проекта. Манифесты и локализации входят в архив.

```sh
bash scripts/prepare-stock-ce-assets.sh --repository --project "$CE_ASSET_CONTAINER" ce-native-pages.tar.gz
mkdir /srv/forge/ce-native-pages
tar -xzf ce-native-pages.tar.gz -C /srv/forge/ce-native-pages
export FORGE_STOCK_ASSETS_DIR=/srv/forge/ce-native-pages
export FORGE_GRAVATAR_ENABLED=false
forge-server serve
```
