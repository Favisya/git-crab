# Стенд с оригинальным web GitLab CE

`forge-ce-web` передаёт HTTP-запросы запущенному GitLab CE. Rails обслуживает страницы, сессии и права. Этот режим нужен для сверки оригинального интерфейса и пилотов, в которых отдельные операции обрабатывает Rust.

```sh
docker compose -f deploy/ce-web.compose.yaml up -d --build
docker compose -f deploy/ce-web.compose.yaml ps
```

Откройте `http://localhost:3443`, когда контейнер GitLab пройдёт проверку готовности. Начальный пароль `root` находится в `/etc/gitlab/initial_root_password` внутри сервиса `gitlab`. Чтобы запустить стенд рядом с нативным Forge, задайте `FORGE_CE_WEB_PORT=3444` для Compose и используйте этот порт в браузере. [Конфигурация эталона](../deploy/ce-web.compose.yaml)

При подключении к существующему тестовому CE параметр `--public-url` должен совпадать с GitLab `external_url`. Тесты шлюза и отчёты об интеграции сохраняют, какой сервер фактически выполнил запрос. Компоненты, встроенные в нативный Forge, перечислены отдельно. [Пилоты Rust Gitaly](../interop/gitaly/README.md) · [Компоненты фронтенда Forge](../frontend/README.md) · [История пилотов шлюза](https://github.com/git-rust/git-rust/blob/415c94b75fdfb4f068887ecccadebe9810dafadf/docs/ce-web.md)
