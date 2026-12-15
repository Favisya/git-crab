# Пилот Rust Gitaly

`forge-gitaly` обрабатывает часть RPC чтения и записи для одного выбранного bare-репозитория. Он пересылает остальные запросы исходному Gitaly. Парные проверки используют Gitaly из GitLab CE 19.6.2 (`06829471c06c8f5b21eb29d8d4d034381d38a9ce`). [Стенд CE](../../docs/ce-web.md)

Соберите бинарник для Linux. Для прогона чтения нужны два проекта в тестовом контейнере CE. У проверяемой ветки первого проекта должны быть по меньшей мере два коммита и `README.md`. Пути репозиториев передаются относительно хранилища контейнера.

```sh
cargo build --locked --manifest-path interop/gitaly/Cargo.toml
GITALY_TEST_REF=refs/heads/main \
  bash tests/compat/gitaly_lab.sh CE_CONTAINER FIRST_GITALY_PATH SECOND_GITALY_PATH FIRST_PROJECT_FULL_PATH
```

Для прогона записи укажите имя владельца приватного тестового проекта и имя второго пользователя без прав на этот проект. Проверка изменяет временные ссылки и использует hooks оригинального CE.

```sh
GITALY_TEST_OWNER=alice GITALY_TEST_PEER=bob \
  bash tests/compat/gitaly_branch_lab.sh CE_CONTAINER GITALY_PATH PROJECT_FULL_PATH PROJECT_ID
```

Примеры слияния, тегов и настройки транспорта сохранены в журнале пилота. [Журнал на коммите 415c94b](https://github.com/git-rust/git-rust/blob/415c94b75fdfb4f068887ecccadebe9810dafadf/interop/gitaly/README.md) · [Отчёт по истории коммитов](../../docs/quality/ce-web-2026-11-27/gitaly-history.json) · [Отчёт о слиянии](../../docs/quality/ce-web-2026-11-27/gitaly-native-merge-commit.json)
