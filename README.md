# Forge Server

Forge Server — одноузловой Git-сервер на Rust и PostgreSQL. В нём работают Git по HTTP и SSH, приватные проекты, группы и роли, задачи, merge requests и часть CI/CD. Мы переносим поведение GitLab FOSS CE 19.6.2. Переключение действующего экземпляра и возврат на CE ещё предстоит подтвердить. [Задачи переноса](https://github.com/git-rust/git-rust/issues)

[Install the original CE browser assets for native Forge](docs/ce-assets.md). The basic Linux and Compose examples use the minimal embedded UI.

## Запуск на Linux

Нужны Rust из `rust-toolchain.toml`, Git, `flock` и запущенный PostgreSQL. Пример использует локальную роль PostgreSQL с правом создать пустую базу `forge`. Путь сокета зависит от установки PostgreSQL.

```sh
cargo build --locked --bin forge-server
createdb forge
export DATABASE_URL='postgresql://localhost/forge?host=/var/run/postgresql'
target/debug/forge-server create-user alice
target/debug/forge-server serve --repos ./repositories
```

Сохраните токен, который напечатала команда `create-user`. В другом терминале проверьте готовность, создайте проект и клонируйте его. Введите токен при запросе пароля.

```sh
curl --fail http://127.0.0.1:3030/health/ready
curl --fail --user alice --json '{"name":"demo"}' http://127.0.0.1:3030/api/projects
git clone http://alice@127.0.0.1:3030/alice/demo.git
```

В пустом клоне сделайте первый коммит и отправьте его по HTTP.

```sh
printf '# Demo\n' > demo/README.md
git -C demo add README.md
git -C demo -c user.name=Alice -c user.email=alice@example.test commit -m 'Initial commit'
git -C demo push -u origin HEAD:main
```

- [Пароль для браузера, Compose и резервные копии](docs/operations.md)
- [Эталонный стенд с оригинальным веб-интерфейсом CE](docs/ce-web.md)
- [Разработка и проверки CI](CONTRIBUTING.md)
- [QA, контракты API и замеры](tests/compat/README.md)
- [Репетиция миграции и барьеры переключения](docs/migration.md)
- [Исходники GitLab и лицензии](docs/upstream.md)
