# Проверки совместимости с GitLab CE

Эталон — GitLab FOSS CE 19.6.2 на `1d622aeef067af01274e9569ac3760c8c15c7e1d`. Запускайте команды из корня Forge. В примерах исходники эталона лежат в `../gitlab-foss`. Локальные сценарии используют отдельный PostgreSQL и настоящий Git. Для прогона против существующей CE используйте тестовый сервер и отдельную учётную запись. [Паспорт эталона](../../docs/quality/ce-replacement-baseline-2026-11-29.md) · [Команды сборки и smoke-тесты](../../CONTRIBUTING.md)

## Схемы API

Проверка отправляет REST-запросы и валидирует ответы по исходным JSON-схемам GitLab. Требуются Python, Ruby и гем `json_schemer` 2.4.0. Для эталонной CE добавьте `--base URL --label ce` и задайте `QA_USERNAME` и `QA_TOKEN`. Сводка и расхождения записываются в `report.json`.

```sh
export FORGE_BIN="$PWD/target/release/forge-server"
cargo build --locked --release --bin forge-server
python3 tests/compat/run.py . ../gitlab-foss --output /tmp/forge-schemas
```

## Каталог REST

Для полного каталога задайте `CE_CONTAINER` для закреплённого CE, `CE_CHECKOUT` для исходников той же версии, `CE_CAPTURE` для Chromium-трассы CE и `OUT` для результатов. Экспорт берёт фактические регистрации Grape из контейнера. Каталог сопоставляет их с исходниками Forge, документацией, request specs и наблюдениями браузера.

```sh
mkdir -p "$OUT"
docker exec -e FORGE_ROUTE_METADATA=1 -i "$CE_CONTAINER" gitlab-rails runner - \
  < tests/compat/ce_routes.rb > "$OUT/ce-rest-routes.json"
python3 tests/compat/route_inventory.py "$OUT/ce-rest-routes.json" --forge . \
  --ce-checkout "$CE_CHECKOUT" --ce-browser-capture "$CE_CAPTURE" \
  --catalog "$OUT/ce-rest-catalog.json"
```

Используйте файл каталога для поиска маршрута, обработчика, клиента и связанной проверки. Сверяйте SHA экспортированного и нормализованного реестров при сравнении двух прогонов. [Сводка и парные запросы](../../docs/quality/ce-rest-contract-inventory.json)

## Оригинальный GitLab QA

`native.py` запускает выбранные исходные RSpec-примеры через `bin/qa`. Установите зависимые гемы из `qa/Gemfile.lock` эталона. Для браузерных наборов нужны Chromium и совместимый ChromeDriver. На существующей CE передайте `--base URL --label ce --group ИМЯ` и задайте `GITLAB_USERNAME`, `GITLAB_PASSWORD` и `GITLAB_QA_ACCESS_TOKEN` владельца тестовой группы. Отчёт сохраняет исполненные примеры и пропуски.

```sh
python3 tests/compat/native.py ../gitlab-foss --suite api --output /tmp/native-forge-api
python3 tests/compat/native.py ../gitlab-foss --suite browser --output /tmp/native-forge-browser
python3 tests/compat/native.py ../gitlab-foss --suite issue-all --output /tmp/native-forge-issues
```

Сценарии шлюза и браузерные сравнения проверяют конкретные операции. Сохраняйте проверенные SHA, режим запуска, фактического исполнителя запроса и расхождения. [Проверки в Chromium](../visual/README.md) · [Сводка прогона 29 ноября](../../docs/quality/ce-replacement-checkpoint-2026-11-29.json)

## Каталог исходного QA

Укажите абсолютный checkout `CE_CHECKOUT`, тестовый адрес `CE_URL`, каталог результатов `QA_OUT` и контейнер закреплённого CE в `CE_CONTAINER`. Используйте Ruby и Bundler из окружения GitLab QA. `--dry-run` сохраняет выбор обычного стенда, а режим метаданных читает декларации для этого и исключённых тестовых окружений.

```sh
mkdir -p "$QA_OUT"
COMPAT_DIR="$PWD/tests/compat"
(
  cd "$CE_CHECKOUT/qa"
  export QA_RSPEC_DRY_RUN=true
  for suite in api browser_ui; do
    bundle exec ruby bin/qa Test::Instance::All "$CE_URL" -- \
      "qa/specs/features/$suite" --dry-run --seed 20261 --format QA::Support::JsonFormatter \
      --out "$QA_OUT/$suite.json"
    bundle exec ruby bin/qa Test::Instance::All "$CE_URL" --test-metadata-only -- \
      "qa/specs/features/$suite" --seed 20261 --require "$COMPAT_DIR/qa_metadata.rb" \
      --format GitRustQAMetadata --out "$QA_OUT/$suite.metadata.json"
  done
)
QA_FLAGS=$(jq -sr 'flatten | [.[].feature_flag | if type == "object" then .name else . end
  | if type == "array" then .[] else . end | select(type == "string")] | unique | join(",")' \
  "$QA_OUT/api.metadata.json" "$QA_OUT/browser_ui.metadata.json")
docker exec -e QA_INVENTORY_FLAGS="$QA_FLAGS" -i "$CE_CONTAINER" /opt/gitlab/bin/gitlab-rails runner - \
  < tests/compat/qa_stock_settings.rb > "$QA_OUT/stock-settings.json"
python3 tests/compat/qa_catalog.py --upstream "$CE_CHECKOUT" --declarations "$QA_OUT" \
  --stock-settings "$QA_OUT/stock-settings.json" --output "$QA_OUT/qa-catalog.json"
```

Добавьте `--native-report ce PATH` или `--native-report forge PATH` для каждого прогона `native.py`, чтобы связать исполненные сценарии с каталогом. В проверке 5 декабря на обоих стендах использовали наборы `api` и `issue-all`. [Результаты, условия служб и исключённые примеры](../../docs/quality/ce-qa-19.6.2.json)

## Каталог GraphQL

[Парный сценарий REST и GraphQL](../../docs/quality/api-contracts-2026-12-12.md) показывает, как получить 66 запросов из исходников CE и выполнить их через Cargo на двух серверах. В него входят приватный проект с задачей и MR, переходы между страницами, проверки ролей и отзыв доступа.

Укажите закреплённый checkout в `CE_CHECKOUT`, адреса обоих тестовых серверов в `CE_URL` и `FORGE_URL`, Chromium-трассу CE в `CE_CAPTURE`, а каталог результатов в `OUT`. Возьмите `graphql` 16.11.0 и TypeScript 4.1.5 из зависимостей этого checkout. Флаги introspection на серверах должны позволять читать схему.

```sh
mkdir -p "$OUT"
jq -Rs '{query: .}' tests/compat/graphql_introspection.graphql > "$OUT/introspection.json"
for side in ce forge; do
  if [ "$side" = ce ]; then base=$CE_URL; else base=$FORGE_URL; fi
  curl --fail --silent --show-error -H 'Content-Type: application/json' \
    --data-binary "@$OUT/introspection.json" "$base/api/graphql" > "$OUT/$side-schema.json"
done
node tests/compat/graphql_catalog.cjs --upstream "$CE_CHECKOUT" \
  --graphql-module "$CE_CHECKOUT/node_modules/graphql" \
  --typescript-module "$CE_CHECKOUT/node_modules/typescript" \
  --ce-introspection "$OUT/ce-schema.json" --forge-introspection "$OUT/forge-schema.json" \
  --ce-browser-capture "$CE_CAPTURE" --output "$OUT/graphql-catalog.json"
```

Каталог связывает объявления GraphQL с прямыми импортами, точками входа Rspack и наблюдаемыми запросами страниц. Для полей он сохраняет фактический тип, nullability, аргументы и расхождение схемы Forge. Проверка прав требует отдельного запроса от нужной роли. [Живые схемы, браузерные наблюдения и парные проверки](../../docs/quality/ce-graphql-19.6.2.json) · [Сбор Chromium-трассы CE](https://github.com/git-rust/git-rust/blob/b60fb17a698b4cdad20fe18ba13454edd12fd34c/tests/visual/capture.py)

## Runner

Для проверки регистрации укажите путь к официальному GitLab Runner. Сценарий регистрирует проектный Runner, проверяет менеджер и отзыв токена. В отчёте отдельно сохраняются расхождения JSON-схемы.

```sh
GITLAB_RUNNER=/path/to/gitlab-runner \
  python3 tests/compat/runner_registration.py --upstream ../gitlab-foss \
  --output /tmp/runner-contract.json
```

## Замеры

`tests/performance.py` измеряет HTTP и Git на фиксированном наборе данных. Для CE добавьте `--base URL` и задайте `BENCH_USER` и `BENCH_TOKEN`. Сравнивайте p50 и p95 при одинаковых `--samples`, `--warmup` и `--clones`. К результатам приложите версии клиента и сервера, режим сборки и характеристики стенда.

```sh
python3 tests/performance.py --label forge-release > /tmp/forge-perf.json
```
