# Приёмка графа и запуска pipeline

6 декабря 2026 года проверили GitLab CE 19.6.2 `1d622aeef067af01274e9569ac3760c8c15c7e1d` и Forge `89e40dcdbc225f926eede02ffb96fe55c830be58` на отдельных синтетических проектах. SHA-256 бинарника Forge `b124a1644aff0ce939d2cfbed8c5ebae2f1158dee8d5600b2adf0fcdd9848ac7`. Для выполнения job использовали официальный GitLab Runner 19.6.0 `9e4c6b50`. Проверки Forge шли с изолированной сетью и локальным PostgreSQL. [Задача #30](https://github.com/git-rust/git-rust/issues/30)

## Запуск и состояния

| Сценарий | Фикстура | Результат |
| --- | --- | --- |
| Push ветки и аннотированного тега, REST, python-gitlab, штатная форма, trigger и ручной запуск расписания | `530f5ffd208db09cb20b5dd90542ddab7085bf25` | Семь запусков дали одинаковые признаки источника, SHA, переменные и результат checkout. [Парный тест](../../tests/compat/ci_pipeline_sources.py) |
| Числовой `parallel`, `parallel:matrix` и `needs:parallel:matrix` | `3068956be69c89bdfc38ab964f85b5ee11bd36cb` | Десять jobs дали одинаковые группы, зависимости и переменные Runner. Одно задание повторили, номера попыток и передача артефактов подтвердились. [Парный тест](../../tests/compat/ci_parallel.py) |
| Обязательные и допустимые сбои, отмена, `.pre`, `.post`, `when` и `needs` | `afa47d802cd348f98b6808bc2ed4eb4f08429317` | Исходные и итоговые статусы шестнадцати jobs и набор фактически выполненных jobs совпали во всех четырёх вариантах. [Парный тест](../../tests/compat/ci_stage_conditions.py) |
| Отложенный запуск и восстановление роли | Синтетические ветки с правилами CI | Переходы от момента запуска таймера до выдачи Runner совпали. Временная потеря роли оставила job в `scheduled`, восстановление роли разрешило постановку в очередь. После перезапуска два Forge-процесса поставили каждый job в очередь ровно один раз. [Таймер](../../tests/compat/ci_delayed_jobs.py) · [Права на момент запуска](../../tests/compat/ci_delayed_authorization.py) |
| Ручной job, ручной bridge и запуск всей стадии | Отдельные синтетические ветки | Обязательный bridge удерживает следующую стадию до запуска. Допустимый ручной bridge оставляет её доступной. Запуск всей стадии ставит в очередь только её ручные jobs и соблюдает права пользователя. [Bridge](../../tests/compat/ci_manual_bridge.py) · [Стадия](../../tests/compat/ci_stage_play.py) |
| Merge request из проекта и приватного форка | `e4079e09baef39bd7c0c8774cb2c92ea88fc9628` для CE и `60d9b909ddf4203a9e3eb0fa829fac8d7af1436f` для Forge | Checkout и переменные совпали для detached pipeline. Штатные кнопка запуска и форма с изменёнными значениями работают. Видимость pipeline и разрешение запускать его в родительском проекте следуют проверенным ролям. [Парный тест](../../tests/compat/ci_merge_request_pipelines.py) |

## Downstream

Оригинальный GraphQL-запрос отобразил три уровня с переходом между двумя приватными проектами. Видимость связей обновилась при выдаче и отзыве роли. Пять последовательных звеньев допустимы в синтетическом цикле, следующее звено получило `pipeline_loop_detected`. При двух конкурирующих запусках под корнем с 999 потомками только один занял последнее место. [Граф](../../tests/compat/ci_downstream_graphql.py) · [Иерархия](../../tests/compat/ci_pipeline_hierarchy.py)

Штатный Runner прошёл динамическое подключение YAML из артефакта, чтение артефакта родительского job и оба `strategy`. У `mirror` совпали статусы при паузах перед выдачей jobs, при повторе и после завершения. Межпроектный Play вернул 403 до постановки в очередь при недоступном целевом ref и 200 после выдачи нужной роли. [Dynamic include](../../tests/compat/ci_child_pipeline.py) · [Артефакт родителя](../../tests/compat/ci_child_needs.py) · [Повтор mirror](../../tests/compat/ci_cross_project_mirror_retry.py) · [Права bridge](../../tests/compat/ci_manual_bridge_access.py)

Dotenv из последней попытки сохранился после перезапуска и передался в дочерний и другой приватный проект с `forward.pipeline_variables: true`. Проверили несколько gzip-частей, допустимый сбой producer, приоритет API variables, `artifacts: false`, удаление артефакта и отзыв роли. SHA фикстур `0913c9e19a88050c2f600fa2d5c488f0a4588829` для CE и `4544fb269911cf7817be95c31a16a3b31cee69e7` для Forge. [Парный тест](../../tests/compat/ci_downstream_dotenv.py)

## Исправленные расхождения

- У CE повтор job с кодом `7` мог унаследовать допуск предыдущей попытки с кодом `3`. Forge заново проверяет код каждой попытки. [Парный тест](../../tests/compat/ci_allow_failure_exit_codes.py)
- Асинхронный запуск detached pipeline через GraphQL на тестовом CE оставался `IN_PROGRESS` после ошибки обработки сериализованного MR. В Forge запросы GraphQL и REST дошли до `SUCCEEDED`.
- После отзыва роли в приватном родительском проекте CE продолжал возвращать идентификатор и имя его bridge через `sourceJob` видимого дочернего pipeline. Forge скрывает оба поля при потере доступа. [Проверка отзыва](../../tests/compat/ci_downstream_graphql.py)
- Четыре одновременных запуска одного bridge создали ровно один downstream на обеих системах. В контрольном прогоне CE вернул `200, 429, 500, 500`. Forge отвечает `200, 400, 400, 400`. [Конкурентный Play](../../tests/compat/ci_manual_bridge.py)
- Массовый Play в CE повторно переводил связанный `mirror` bridge в `pending` с тем же дочерним pipeline, который оставался в `manual`. Forge сохраняет состояние bridge и запускает остальные ручные jobs стадии. [Парный тест](../../tests/compat/ci_stage_play.py)

## Сборка и обновление

Штатный пакет фронтенда из `452` файлов собрали дважды. SHA-256 архива `b39bd539b2d762dcfdd12b780f3fb9c139f4ac69622b376dc6cd25d603e3d0bb`, манифеста `73ebb0044aadddf893aaaf5397077576798a50fd6ff46ceecedf0fe8b53ab25c`. В тесте обновления с `e2a2f6bbed5fa1327e3c34438d9a83d09dede05a` тот же токен прочитал прежние pipeline и jobs. Runner завершил два задания из базы до обновления с сохранением их идентификаторов. Проверку выполнили на временной базе.

Прошли `79` модульных и `40` серверных тестов готового снимка.

```bash
cargo test --offline --bin forge-server
cargo test --offline --test server -- --ignored
```

Парные сценарии запускаются скриптами из `tests/compat`. Граф стадий проверили с локальным PostgreSQL, закреплённой ревизией GitLab CE и официальным Runner.

```bash
FORGE_BIN=/path/to/forge-server python3 tests/compat/ci_stage_conditions.py \
  --runner /path/to/gitlab-runner \
  --upstream /path/to/gitlab-ce \
  --output /tmp/forge-stage-conditions.json
```
