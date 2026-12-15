# Приёмка нативного цикла merge request

Сверили GitLab CE 19.6.2 `1d622aeef067af01274e9569ac3760c8c15c7e1d` и Forge `2d1a093b0196a3173ed074e41c9305aa57a8e3dd` поверх `main` `da82ba3`. SHA-256 бинарника Forge `d2c6a496d7e00e5ddff4250a748d89527dfc0000e0273408d4661dc84a153a89`. На обоих стендах использовали синтетические проекты и одни и те же Git-объекты. [Задача #27](https://github.com/git-rust/git-rust/issues/27) · [PR #246](https://github.com/git-rust/git-rust/pull/246)

- Четыре штатных примера GitLab QA прошли на обоих стендах. Chrome проверил создание MR, создание с меткой и вехой, скачивание diff и patch. Отдельный Chromium-прогон Forge открыл исходный патч через выбор версии после force-push.
- Прямой и приватный fork MR сохранили свои исходный и целевой проекты. Для каждого сохранённого diff сравнили base, start, head, список коммитов, патч и `patch_id_sha`. После fast-forward и force-push прежние версии читались по прежним ID. Проверили выдачу истории по страницам, роли доступа и ответ на неизвестный ID. Серверный тест подтвердил чтение прежней версии после рестарта.
- Изменение цели при открытом MR записывает новую версию. Закрытие и обновление ветки закрытого MR сохраняют опубликованную историю. Повторное открытие снимает текущие исходный и целевой SHA. В одном прогоне CE записал повтор той же версии при переоткрытии. Forge записывает одну версию на операцию. В одном быстром прогоне CE вышел за 40-секундный предел проверки трёх версий. При ожидании промежуточного состояния история совпала. Forge сохранил оба SHA и дифф промежуточного коммита.
- Официальный GitLab Runner 19.6.0 выполнил задание ветки MR на обоих стендах. Список pipeline карточки вернул нужный SHA, статус `success` и источник `push`. Reporter прочитал список, посторонний получил 404. Developer создал и разрешил файловую и строковую ветки обсуждения и одобрил MR. Reporter получил 403 при одобрении и 401 при слиянии.
- Слияние с открытым обсуждением вернуло 405. При конфликте и устаревшем SHA совпали ответы и SHA целевой ветки. После разрешения обсуждений слияние сохранило правильных родителей и событие `accepted`. Для новых проектов через API v4 Forge применяет настроенный в CE метод по умолчанию `merge`. Явная настройка проекта имеет приоритет. Запрос с явным `null` сохраняет прежнюю политику Forge.
- История существующих проектов начинается с первой зафиксированной операции после обновления. Приёмка CI в этой карточке включает ручное слияние и pipeline исходной ветки. Pipeline с источником `merge_request_event` входит в CI-приёмку. [Задача #30](https://github.com/git-rust/git-rust/issues/30)

## Команды проверки

Для парного прогона использовали облачные тестовые драйверы в `scratch/issue27-acceptance.FedAZh`, PostgreSQL, Chromium и официальный Runner. Для CE использовали тестовые токены из переменных окружения.

```sh
work=/workspace/scratch/issue27-acceptance.FedAZh
export FORGE_BIN="$work/forge-reviewed"
export PYTHONPATH="/workspace/forge-issue27-tools:$PWD/tests/compat"
export NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
ce=http://127.0.0.1:3456

python -B "$work/paired-diff-versions-exact.py" ce
python -B "$work/paired-diff-versions-state.py" ce
WAIT_FOR_INTERMEDIATE=1 python -B "$work/paired-fork-history.py" ce
python -B "$work/paired-merge-lifecycle.py" ce
python -B "$work/paired-mr-review.py" --base "$ce" --runner /workspace/forge-ci-pr233-tools/gitlab-runner

BROWSER_HISTORY_CHECK=1 python -B "$work/paired-diff-versions-exact.py" forge
python -B "$work/paired-diff-versions-state.py" forge
python -B "$work/paired-fork-history.py" forge
python -B "$work/paired-merge-lifecycle.py" forge
python -B "$work/paired-mr-review.py" --runner /workspace/forge-ci-pr233-tools/gitlab-runner
. /workspace/forge-qa-runtime/activate.sh
python -B "$work/original-mr-qa.py" ce
python -B "$work/original-mr-qa.py" forge

export CHROMIUM=/usr/bin/chromium
export PYTHONPATH="/workspace/forge-issue27-tools/python:$PWD/tests:$PYTHONPATH"
python -B tests/fork_reviews.py
python -B tests/squash_merge.py --browser
python -B tests/squash_policy.py

cargo fmt --all -- --check
node --check web/reviews.js
cargo test --locked --offline -j1 -p forge-server --no-run --message-format=json
cargo test --locked --offline -j1 -p forge-server --test server -- --include-ignored --test-threads=1
cargo test --locked --offline -j1 -p forge-server --bin forge-server
cargo clippy --locked --offline -j1 -p forge-server --all-targets --all-features -- -D warnings --cap-lints warn
```

Прошли 19 серверных и 65 модульных тестов. Два модульных теста с отдельными фикстурами пропущены по штатной разметке. Clippy вывел семь предупреждений, которые уже присутствовали на исходном `main`. Отдельные прогоны Fork MR и squash подтвердили защиту ветки, браузерный сценарий, конкурентную смену политики и повтор операции после восстановления.
