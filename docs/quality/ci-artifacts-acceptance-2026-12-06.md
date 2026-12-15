# Приёмка кэша, артефактов и CI Job Token

6 декабря 2026 года сверили Forge и GitLab CE 19.6.2 `1d622aeef067af01274e9569ac3760c8c15c7e1d` на отдельных синтетических проектах. Проверки использовали официальный GitLab Runner 19.6.0 `9e4c6b50`. [Задача #38](https://github.com/git-rust/git-rust/issues/38) · [PR #233](https://github.com/git-rust/git-rust/pull/233)

| Сценарий | Результат |
| --- | --- |
| Shell и Docker cache | По пять пайплайнов на каждом исполнителе. Runner восстановил те же байты через запасной ключ, после очистки пропустил старое поколение, повторно записал и восстановил файл. SHA-256 старого ZIP сохранился. Парные SHA-256 `d307d57ece7cf9bae2df6fd0738ba98e5eea16fa543ccdfeaef585772f06224e` для Shell и `54775d49f8a954f39074c2c1dcf57b6ee78963ce5971b19d8fe7d3f3eafca1a3` для Docker. [Тест Shell](../../tests/compat/runner_cache.py) |
| Обновление с `main` | Обновление базы `c98c4182` сохранило ZIP и lookup по ref, байты зашифрованного dotenv, срок хранения и ID исходного задания. Официальный Runner завершил новую попытку прежнего задания. [Тест обновления](../../tests/compat/ci_artifact_upgrade.py) |
| ZIP и вложения | Сверили скачивание, ETag, выдачу по ref, права проектных ролей и удаление. Chromium проверил оригинальные Download, Browse, File и Keep с реальными архивами Runner. Оригинальный список артефактов сохранил доступ Reporter к чтению. Owner удалил выбранную запись, при этом соседний архив сохранился. Смешанная межпроектная и устаревшая выборки отклонены атомарно. [Управление артефактами](../../tests/visual/stock_artifact_management.py) [Права доступа](../../tests/compat/ci_artifact_access.py) · [Удаление и схема API](../../tests/compat/ci_artifact_delete.py) · [Парный Chromium](../../tests/visual/stock_job_artifacts.py) |
| Ref и сроки | Проверили ветку, тег, запрет поиска по SHA, detached MR отдельно от ветки, удержание последнего пайплайна, удаление ref и массовую очистку. При отдельном прогоне настроек Forge применял установки экземпляра и проекта. Для доступа использовали роли Owner, Maintainer, Developer, Reporter, постороннего и Runner. Парный SHA-256 по refs `ff0af735cceaacd7656f25429bdf5b77d153a342528b25c7f4803c9d40ae4195`, по очистке и сохранению настроек на уровне pipeline `eea4953ac6577fb7588b0d25f40dfb29d4c6536501014e146d25e9fcf69a87b8`. [Ref](../../tests/compat/ci_artifact_refs.py) · [Retention](../../tests/compat/ci_artifact_retention.py) · [Массовая очистка](../../tests/compat/ci_artifact_bulk_retention.py) |
| JUnit и Code Quality | Сверили реальные gzip JUnit и JSON Code Quality, загрузку, списки, выдачу и историю попыток. Для списков и агрегатов 150 проверок дали одинаковые статусы и нормализованное содержимое. Штатная вкладка Tests открыла подробности упавшего кейса и ссылку на вложение в ZIP. Два падения на ветке по умолчанию увеличили счётчик с одного до двух. Падение на feature-ветке его не изменило. История сохранилась после удаления отчёта, а другой проект не увидел записи. [История падений](../../tests/visual/stock_pipeline_test_history.py) [Штатная вкладка Tests](../../tests/visual/stock_pipeline_tests.py) |
| Coverage | По три задания на обеих системах. Распакованный Cobertura и JaCoCo совпали побайтно. Аннотация со ссылкой видна на странице задания и сохраняется после удаления gzip. Прямой REST для аннотаций возвращает `400`. SHA-256 `fdf0f8983bfcda81b7ac1ce17b20fed118cb033165a60777e9523d2240005dec`. [Парный тест](../../tests/compat/ci_report_artifacts.py) |
| Диапазон переменных CI | Официальный Runner проверил приоритет project, ближайшей группы и instance, file variables, защищённые значения и вложенные пайплайны. Повтор после рестарта сохранил выдачу dotenv, проверил выбор производителя, удаление и отзыв доступа. [Instance](../../tests/compat/ci_instance_variables.py) · [Группы и дочерний pipeline](../../tests/compat/ci_child_scoped_variables.py) · [Dotenv](../../tests/compat/ci_downstream_dotenv.py) |
| Межпроектный `CI_JOB_TOKEN` | Два запроса одного работающего job создали два downstream с `source=pipeline` и обратной ссылкой. Отказ сверили без allowlist, без нужной роли, на защищённом ref, при выключенном CI и после завершения job. Приложение удаляет токен из `TRIGGER_PAYLOAD`. Парный SHA-256 `8de5ad04285bc32ca052af6c5df130ce5589b5dba392c4878db2b49e5ae3f1fb`. [Парный тест](../../tests/compat/ci_job_token_triggers.py) |

## Сборки

`70a46661ef9bb84d8aa20182dfdace3902c8774f` · `b8db15a3ab943c78415f58191d570f9270d09a5b64da003c51431f0613daa225`. На ней проверили Shell и Docker cache, исходную интеграцию JUnit и Code Quality, сохранение базы при обновлении.

`690eedd3b9298f9549d790709c12f1485d0d7dda` · `90c0dae4cad56cd6b1e652324d77c786cdc5eaa6f812645ecd18c4d712ba5801`. На ней сверили первый полный сценарий `CI_JOB_TOKEN` и оригинальные ZIP, Browse, File и raw.

`c07d140eb69c8b857842a64acd4c4ca77122bb78` · `fc374d7936985a690b4662624ce5dcc598dcbbe25c50473e01f9b0e0b50f27e7`. Прошли `87` модульных и `42` серверных теста. На этой сборке проверили конечную политику CI Job Token, проектную очистку, refs и оригинальную вкладку Tests. Пакет `467` файлов воспроизвели побайтно, SHA-256 `680982c218b04304664e0fd4be3984f853b7460ecc2cb95e863a74d833def274`.

`684690e785e75989242602ae60b9bbcb539a4391` · `017923eb09fbcbf987e95e9533ce032a2c0abf706a019abccd8071d05d6c4667`. Прошли оригинальное управление артефактами, Keep в обоих маршрутах и отчёты Cobertura, JaCoCo и annotations. Пакет `470` файлов воспроизвели побайтно, SHA-256 `96797ccc1ddb0b7ea4611d38dd2f84a2e129d92b9c860b1630e4042bc2a19b7e`.

`fb738f6caac1c13790407b8108ad4431bb0fb973` · `0ebc49d98bbcdca3a57a47f16c20e784e2eb38feba6ed7bf04207021220df860`. Финальная сборка прошла `88` модульных и `42` серверных теста. На том же бинарнике повторили парные проверки артефактов, CI Job Token, истории JUnit, управления артефактами и двух Runner. Миграция сохранила ZIP, зашифрованный dotenv и повтор прежнего задания.

## Наблюдаемые различия

- Чтение метаданных приватного вложения через прямой URL File подчиняется той же проверке, что скачивание и браузер ZIP. CE в проверенном случае возвращал метаданные имени и размера при отказе на скачивание.
- В тесте GitLab CE REST Keep вернул `404` для прошедшего срок, но удерживаемого ZIP. Штатный Keep под теми же условиями сделал `302` и очистил срок хранения. Forge повторяет различие этих маршрутов. JUnit без ZIP не открывает Keep.
- Forge ограничивает загрузку артефактов `16` МиБ. На закреплённом стенде CE настройка `max_artifacts_size` равна `100` МиБ.
- В списке CE есть отдельный `metadata.gz`. Forge читает каталог самого ZIP.
- Forge разрешает запуск по CI Job Token в состоянии `running`. CE принимает также запросы в `canceling`.
- Приёмка Cobertura, JaCoCo и Code Quality охватывает сохранение и выгрузку отчётов. Визуализация покрытия и замечаний Code Quality в MR остаётся отдельным сценарием.

```bash
cargo test --offline --bin forge-server
cargo test --offline --test server -- --ignored
```
