# Доступ к коду проекта

Сверили GitLab CE 19.6.2 `1d622aeef067af01274e9569ac3760c8c15c7e1d` и Forge `08db2280afaea5ae8bf124fe35280fd69b47cea9` поверх `main` `7cc3904`. SHA-256 бинарника Forge `52bb2566dc2bded79551ba4d0eae4c83dc458d8ebf0af1d9a7a0a1e284327ffe`. На обоих стендах использовали одни и те же синтетические Git-объекты. [Задача #274](https://github.com/git-rust/git-rust/issues/274)

| Уровень репозитория | Наблюдаемый допуск |
| --- | --- |
| `enabled` | Чтение кода следует видимости проекта и членству. В публичном проекте код доступен анонимно. В `internal` внешний аккаунт без членства получает отказ. |
| `private` | Публичный и `internal` проекты дают доступ к коду участникам, включая прямого Guest. В приватном проекте Guest получает метаданные, а чтение кода требует Reporter или более высокой роли. |
| `disabled` | Чтение кода закрыто до повторного включения, в том числе Owner. Метаданные проекта, задачи и Wiki используют собственные настройки доступа. |

В матрице использовали шесть ролей и десять состояний публичного, приватного и `internal` проекта. Совпали 1 500 наблюдений по REST и браузерным URL, 60 GraphQL-проверок и 60 Git HTTP-проверок. Сравнили основную страницу, Blob, Raw, ветки, теги и сравнение. При закрытом коде дерево и файл возвращают 403, ветки и коммит возвращают 404. При повторном включении Git возвращает прежний OID. В GraphQL совпали признаки права на форк и создание MR, включая обычного внутреннего пользователя с правом чтения кода.

Owner и Maintainer могут менять настройки. Reporter и посторонний получают 403. Изменения `repository_access_level`, `builds_access_level` и `merge_requests_access_level` проверяются в одной транзакции. При конфликте запрос возвращает 400 и остальные поля сохраняют прежние значения. Повторное включение репозитория применяет только явно переданные изменения CI и MR. Проекты, созданные до миграции, сохраняют прежний доступ до явной настройки. Для явного `null` Forge возвращает 400. GitLab CE 19.6.2 в этом случае вернул 500.

На обоих стендах официальный Runner 19.6.0 прочитал репозиторий до ограничения. Повторный Git-запрос из выполнявшегося задания получил отказ после `disabled`, а REST CI вернул 403. Та же роль прочитала и записала Wiki. После восстановления настроек задание завершилось успешно и исходный SHA сохранился.

Совпали 16 запросов Git SSH. На Forge ранее выданный LFS-грант получил 403 при `disabled` и снова прошёл проверку после включения. Таблица результатов содержит статусы всех проверенных маршрутов, GraphQL-поля и ответ Git HTTP для каждой роли и состояния. [Данные прогона](project-repository-access-2026-12-04.json)

## Команды проверки

Парный прогон использовал Chromium, Playwright, Git, PostgreSQL и GitLab Runner 19.6.0 в облачной рабочей среде. Драйверы и журналы сохранены в её каталоге `scratch`. Для команд CE нужны `QA_USERNAME`, `QA_TOKEN` и `GITLAB_QA_ADMIN_ACCESS_TOKEN` тестового стенда.

```sh
export PYTHONPATH="$PWD/tests/compat"
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
work=/workspace/scratch/issue274-final.Xrgp1L
runner=/workspace/forge-ci-pr233-tools/gitlab-runner
ce=http://127.0.0.1:3456

python "$work/access-pair.py" --base "$ce" > "$work/matrix-ce.json"
python "$work/access-pair.py" --base "$ce" --browser-only > "$work/browser-ce.json"
python "$work/runner-policy.py" --base "$ce" --runner "$runner" > "$work/final-runner-ce.json"
python "$work/ssh-ce.py" > "$work/ssh-ce.json"

export FORGE_BIN="$work/forge-accepted"
sha256sum "$FORGE_BIN"
python "$work/access-pair.py" > "$work/accepted-matrix.json"
python "$work/runner-policy.py" --runner "$runner" > "$work/accepted-runner.json"
python "$work/ssh-forge.py" > "$work/accepted-ssh.json"
python "$work/settings-forge.py" > "$work/accepted-settings.json"
python "$work/internal-fork.py"
```

```sh
cargo fmt --all -- --check
cargo test --locked --offline -j1 -p forge-server --no-run --message-format=json
cargo test --locked --offline -j1 -p forge-server --test server -- --include-ignored --test-threads=1
cargo test --locked --offline -j1 -p forge-server --bin forge-server
cargo clippy --locked --offline -j1 -p forge-server --all-targets --all-features -- -D warnings --cap-lints warn
```

Прошли 19 серверных и 65 модульных тестов. В обычном модульном прогоне пропущены два теста с отдельными фикстурами. Clippy вывел те же 11 предупреждений, что и на `main` `7cc3904`.
