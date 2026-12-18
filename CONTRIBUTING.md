# Участие в разработке

## Ветки

Работа ведётся только через отдельные ветки: `master` не пушится напрямую, изменения попадают в него через pull request (MR).

Формат имени ветки: `<type>/<short-description>`.

- `<type>` — тип изменения: `feat`, `fix`, `chore`, `docs`, `refactor`.
- `<short-description>` — короткое описание латиницей в kebab-case, без пробелов и заглавных букв.

Примеры:

- `feat/strategy-presets`
- `fix/service-restart`
- `chore/bump-0.2.1`
- `docs/contributing`

Ветка создаётся от актуального `master`:

```powershell
git checkout master
git pull
git checkout -b feat/short-description
```

## Коммиты

- Сообщение на русском, в повелительном наклонении, без точки в конце: «Добавить …», «Исправить …», «Обновить …».
- Один коммит — одно логическое изменение.
- Не смешивайте в одном коммите переименования, форматирование и правки логики.

## Pull request

1. Запушьте ветку и откройте PR в `master`.
2. В описании укажите: что изменено и зачем, как проверить, скриншоты при изменениях интерфейса.
3. Перед открытием PR прогоните проверки:

```powershell
cargo fmt --check
cargo test
cargo build --release
```

4. PR мержится после ревью. После мержа ветку можно удалить.

## Версии и релизы

Версия хранится в одном месте — `Cargo.toml` (`version`):

- интерфейс получает её при сборке через `env!("CARGO_PKG_VERSION")`, в `ui/app.slint` номер не дублируется;
- `Cargo.lock` обновляется автоматически при следующем `cargo check` / сборке;
- в `README.md` и других файлах номер версии не пишется.

Порядок выпуска:

1. Ветка `chore/bump-X.Y.Z`: изменить `version` в `Cargo.toml` и прогнать `cargo check` (обновит `Cargo.lock`).
2. Проверки: `cargo fmt --check`, `cargo test`, `cargo build --release`.
3. PR и мерж в `master`.
4. Тег `vX.Y.Z` (совпадает с `Cargo.toml`) и GitHub Release с собранным `ZapretGUI.exe` (portable, без внешних DLL).
