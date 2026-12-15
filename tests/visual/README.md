# Сравнение интерфейсов в Chromium

Подготовьте тестовые GitLab CE 19.6.2 и Forge. Нужны Git, Python с Playwright, Pillow и NumPy, одинаковые системные шрифты и один Chromium. Укажите его через `CHROMIUM` или установите Chromium из Playwright. [Запуск Forge](../../README.md) · [Стенд CE](../../docs/ce-web.md)

Создайте тестового пользователя с одинаковыми именем и логином на обоих серверах. Во внешних приватных JSON-файлах задайте `base`, `username`, `password` и `token` с правами API и записи Git. Сценарий создаст приватный проект `interface-parity` с одинаковыми Git-коммитами, задачей, MR и страницей Wiki.

```sh
python3 tests/visual/fixture.py --ce /private/ce.json --forge /private/forge.json --output fixture.json
python3 tests/visual/capture.py --side ce --config /private/ce.json --fixture fixture.json \
  --revision 19.6.2 --output result/ce
python3 tests/visual/capture.py --side forge --config /private/forge.json --fixture fixture.json \
  --revision "$FORGE_REVISION" --output result/forge
python3 tests/visual/compare.py --reference result/ce --candidate result/forge --output result/diff
```

Задайте `FORGE_REVISION` из фактически развёрнутой сборки и используйте новый каталог результата для каждого прогона. Снимки делаются в двух размерах, 1440 × 900 и 390 × 844. `comparison.json` хранит долю отличающихся пикселей и проверки содержимого. `--require-exact` завершает прогон сравнений ошибкой при расхождении. Для проверки фоновых изменений повторите захват CE и сравните его первый и второй снимки с `--repeat-reference`.

Обычные переходы из интерфейса проверяет `journeys.py`. Сбор доступных ролей и названий через `--controls-only` полезен для проверки подписей элементов. Порядок Tab и отправку форм проверяйте отдельными сценариями.

```sh
python3 tests/visual/journeys.py --side ce --config /private/ce.json --fixture fixture.json \
  --output result/ce/journeys.json --require-pass
python3 tests/visual/journeys.py --side forge --config /private/forge.json --fixture fixture.json \
  --output result/forge/journeys.json --require-pass
```

Браузерный бенчмарк измеряет время от запроса документа до проверенного кадра с готовым содержимым. Для сравнения задайте одинаковые ресурсы, нагрузку и версии клиентов. Отчёт отдельно хранит p50 и p95 для холодного и прогретого HTTP-кеша и сохраняет ошибки замеров.

```sh
python3 tests/visual/performance.py --ce /private/ce.json --forge /private/forge.json \
  --ce-revision 19.6.2 --forge-revision "$FORGE_REVISION" --fixture fixture.json \
  --environment "$VERIFIED_DEPLOYMENT_CONDITIONS" --output result/browser-latency.json
```

[Изолированный прогон, варианты фикстур и методика замеров на коммите 415c94b](https://github.com/git-rust/git-rust/blob/415c94b75fdfb4f068887ecccadebe9810dafadf/tests/visual/README.md)

## Проверка без исходного сервера

Прогон `standalone` открывает вход, проект, дерево, Blob, историю, ветки, теги, задачи, MR и настройки профиля. `--local-origin-only` отключает service workers, блокирует внешние HTTP и WebSocket и завершает Chromium-прогон ошибкой, если обнаружит обращение к другому origin, включая редиректы. Отчёт сохраняет origin без пути и параметров. В этом режиме `candidate.py` также проверяет, что страницы и переходы показывают ожидаемое содержимое. Для сборки со штатным Blob задайте `FORGE_STOCK_ASSETS_DIR` с проверенным пакетом ресурсов CE. Для изолированной установки `FORGE_GRAVATAR_ENABLED=false` отключает внешние аватары авторов коммитов.

```sh
FORGE_GRAVATAR_ENABLED=false python3 tests/visual/candidate.py --binary target/debug/forge-server \
  --revision "$FORGE_REVISION" --fixture fixture.json --output result/standalone \
  --suite standalone --local-origin-only --with-journeys
```

`--suite stock-repository` проверяет корень дерева, вложенный каталог, файл с кодом и README. Прогон требует видимое содержимое и исходные точки входа Webpack GitLab CE. Для Forge используйте пакет, подготовленный с `--repository`. [Пакет ассетов](../../frontend/README.md)

С объединённым пакетом `--repository --project` флаг `--stock-shell` проверяет загрузку оригинальной навигации и хлебных крошек, успешную загрузку ассетов и отсутствие ошибок в ответах GraphQL. В паре с `--with-journeys` Chromium также переходит из раздела Code в репозиторий и завершает сессию через меню пользователя.

Для прогона настроек подготовьте архив командой `scripts/prepare-stock-ce-assets.sh --repository --project CE_CONTAINER account-assets.tar.gz account`. Распакуйте его и передайте каталог через `FORGE_STOCK_ASSETS_DIR`. Передайте `--suite account-settings --stock-shell --controls-only --local-origin-only` в `candidate.py` с той же фикстурой. Chromium проверит исходные экраны профиля, почты, уведомлений, SSH, PAT и активных сессий на двух ширинах.

## Контракты страниц CE

`--suite frontend-contracts` сохраняет HTTP-методы, пути, статусы, имена операций GraphQL и заголовки ассетов для страниц входа, проекта, репозитория, профиля, Work Items и MR. Значения query string, данные авторизации и тела GraphQL в отчёт не попадают. Используйте одноразовую фикстуру.

```sh
python3 tests/visual/capture.py --side ce --config /private/ce.json --fixture fixture.json \
  --revision 1d622aeef067af01274e9569ac3760c8c15c7e1d --output result/contracts-ce \
  --suite frontend-contracts --controls-only
FORGE_STOCK_ASSETS_DIR=/srv/forge/ce-project-assets FORGE_GRAVATAR_ENABLED=false \
  python3 tests/visual/candidate.py --binary /path/to/forge-server --fixture fixture.json \
  --revision "$FORGE_REVISION" --output result/contracts-forge --suite frontend-contracts \
  --pages project --stock-project --controls-only --local-origin-only
python3 tests/visual/source_inventory.py --checkout /path/to/gitlab-foss \
  --revision 1d622aeef067af01274e9569ac3760c8c15c7e1d \
  --capture result/contracts-ce/controls.json --forge-capture result/contracts-forge/controls.json \
  --output result/frontend-inventory.json
```

`--stock-project` требует оригинальный JS страницы проекта и завершает прогон ошибкой, если запрошенный ассет недоступен. `--local-origin-only` обходит браузерный HTTP-кеш, запрещает service workers и завершает прогон ошибкой при обращении к другому origin. Для проверки русской локали передайте `--locale ru-RU`. Для привязки имён операций к источникам запустите `tests/compat/graphql_catalog.cjs` с `--ce-browser-capture result/contracts-ce/controls.json` и live-схемами. [Подготовка пакета](../../frontend/README.md#исходные-ассеты-главной-страницы-проекта) · [Карта владельцев](../../docs/quality/ce-frontend-owners.md)

## User page and Releases

Use the [route audit](../../docs/quality/ce-web-routes.md) with the private `interface-parity` project, owner and fixture from `fixture.py` above. Use disposable accounts named `webparity` with that display name, no bio and the same avatar. The recorded pair used `web/gitlab-ui/no_avatar.png`. Disable external avatars on both instances. The checks reject off-origin requests and failed assets. Keep credentials, raw accessibility snapshots and captures outside the checkout.

Use one Chromium binary. The recorded runs used Chromium 156.0.8078.79, 1440 × 900 and 390 × 844. Set `OUT` to an existing private directory, put `ce.json`, `forge.json` and `fixture.json` there and set `FORGE_REVISION` to the deployed SHA. Use the full [native asset installation](../../docs/ce-assets.md) with the reference stopped for the Forge half.

```sh
export CHROMIUM=/usr/bin/chromium
npm install --prefix "$OUT/tools" --ignore-scripts --no-audit --no-fund playwright@1.62.1 pngjs@7.0.0
export NODE_PATH="$OUT/tools/node_modules"
capture_routes() {
  for state in empty populated profile
  do
    for locale in en-US ru-RU
    do
      node tests/visual/web_routes.cjs --config "$OUT/$1.json" --side "$1" --revision "$2" \
        --fixture "$OUT/fixture.json" --state "$state" --locale "$locale" \
        --output "$OUT/$1-$state-$locale" || return 1
    done
  done
}
capture_routes ce 1d622aeef067af01274e9569ac3760c8c15c7e1d
```

The CE run updates the owner's language preference before signed-in checks. Each populated run creates one `interface-v1` release at the fixture head or verifies the existing release. The profile pass verifies the personal project after the release exists. Start with a new fixture for another empty run. Stop the disposable CE instance, verify its origin is unreachable and run the same checks against native Forge.

```sh
capture_routes forge "$FORGE_REVISION"
for state in empty populated profile
do
  for locale in en-US ru-RU
  do
    python3 tests/visual/compare.py --reference "$OUT/ce-$state-$locale" \
      --candidate "$OUT/forge-$state-$locale" --output "$OUT/diff-$state-$locale"
  done
done
```

Read `capture.json` for the destination, CE page ID, accessible controls and differences for each check. We verify private denial in Chromium and through the API. The owner opens the user page directly and via the account menu, follows New release or the release title, verifies the form or stored notes, and exercises reload and browser history. The Forge run also checks the old query links. The pixel comparison uses no masks. Review all visual differences even when the behavioral checks pass.

Unexpected failures go into `unexpected` and exit nonzero. [Known gaps](web_gaps.json) remain visible on each row. Pass `--strict` to fail on those too. Remove a gap in the PR that fixes it. For the negative control the command below should fail with `unexpected page or fallback`. It substitutes Forge's HTTP 200 user view for the Edit profile document inside one browser context.

```sh
node tests/visual/web_routes.cjs --side forge --revision "$FORGE_REVISION" \
  --config "$OUT/forge.json" --fixture "$OUT/fixture.json" --state empty --locale en-US \
  --inject --output "$OUT/fallback"
```
