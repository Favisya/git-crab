# Разработка Forge Server

Выберите критерий из задачи переноса, создайте отдельную ветку с номером задачи и откройте PR в `main`. Укажите проверенный SHA, роли участников сценария и результат на Forge и CE. Для части задачи используйте `Refs #N`. Связывайте PR через GitHub Development и используйте `Closes #N`, когда есть подтверждение всех критериев. [Задачи переноса](https://github.com/git-rust/git-rust/issues)

Переиспользуйте проверки прав рядом с операцией записи. Для конкурентных изменений повторно проверяйте состояние в транзакции или под блокировкой. Сохраняйте поддерживаемые сценарии со старыми данными и проверяйте повтор операций после ошибки.

## Проверки

`check-rust` использует версию Rust из `rust-toolchain.toml`. Он проверяет форматирование, Clippy и Cargo-тесты. Для быстрого прогона передайте имя пакета.

```sh
./scripts/check-rust
./scripts/check-rust forge-ce-web
```

Интеграционные проверки используют временный PostgreSQL. Добавьте в `PATH` его серверные и клиентские утилиты, включая `initdb`, `postgres`, `pg_isready`, `pg_dump` и `pg_restore`. Для сквозного прогона в браузере установите Playwright для Python и Chromium. Флаг `--gitlab-client` дополнительно требует `python-gitlab`.

```sh
cargo build --locked --bin forge-server
FORGE_BIN="$PWD/target/debug/forge-server" python3 tests/smoke.py
FORGE_BIN="$PWD/target/debug/forge-server" CHROMIUM=/usr/bin/chromium \
  python3 tests/smoke.py --browser --gitlab-client
```

После изменения зависимостей Rust запустите `./scripts/check-dependencies` с Cargo Deny 0.22.2. `./scripts/check-secrets` проверяет историю через Gitleaks 8.30.1 и требует полный клон. Для существующих Python-тестов CI использует `ruff check --no-cache tests scripts` с Ruff 0.17.6. [Конфигурация проверок](.github/workflows/quality.yml)

Новые проверки добавляйте в Rust или используйте штатные сценарии GitLab QA. Перенос существующих Python-проверок отслеживается отдельно. [Задача #210](https://github.com/git-rust/git-rust/issues/210)

После изменения `frontend/` пересоберите `web/gitlab-ui/`. CI сверяет результат с деревом репозитория.

```sh
npm --prefix frontend ci --ignore-scripts --no-audit --no-fund
npm --prefix frontend run build
```

Сохраняйте происхождение и лицензию обновляемых сторонних файлов. К изменению поведения прикладывайте результат существующего теста или узкую регрессионную проверку. [Исходники и лицензии](docs/upstream.md) · [Запуск QA и замеров](tests/compat/README.md)
