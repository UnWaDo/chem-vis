---
name: molviz-module
description: Создаёт и проверяет пользовательские модули WebAssembly для Molviz. Используй для добавления чтения файлов, экспорта, анализа молекул, преобразования координат и оформления через API 1 с установкой из файла .wasm.
---

# Создание модуля Molviz

Определи тип команды, пример входа, ожидаемый результат и единицы измерения. Для каждого расширения выбери собственный `id`. Подготовь исходный код, собираемый `.wasm` и пример, на котором пользователь сможет проверить результат.

## Выбрать команду

| `kind` | Что получает и возвращает модуль | Где запустить |
| --- | --- | --- |
| `tool` | Геометрия → текст отчёта | **Tools → User modules** |
| `export` | Одна геометрия → текст файла | **File → Export… → Format** |
| `import` | Байты выбранного файла → XYZ | **File → Import with module** |
| `transform` | Геометрия → XYZ | **Tools → User modules** |
| `view` | Геометрия → текст TOML с настройками вида | Список видов |

Все результаты должны быть непустым текстом UTF-8. Для XYZ запиши число атомов, комментарий и строки `элемент x y z` в Å. У нескольких кадров сохраняй число атомов и порядок элементов. При открытии XYZ связи определяются по расстояниям. Для `view` возьми за образец экспортированный пользователем вид или начни с такого TOML.

```toml
version = 1
style = "BallAndStick"
labels = "None"
show_cell = true
show_arrows = false

[appearance]
background = [22, 28, 36]
```

## Выбрать входные данные

При `input` равном `xyz` или без этого поля поступает один кадр XYZ. Для `import` всегда поступают исходные байты. Для доступа к связям, зарядам и ячейке укажи `"input":"json"`.

В JSON читай `elements`, `positions` в Å и `bonds` с парами индексов от нуля. Поле `bond_orders` содержит коды `"1"`, `"2"`, `"3"`, `"ar"`, `"am"` в порядке связей. Значение `null` обозначает отсутствие заданных порядков, пустой массив означает явное отсутствие связей. Дополнительные поля включают `name`, `comment`, `frame` от нуля, `energy` в Eh или `null`, `names`, `atom_ids`, `types`, `sybyl_types`, `charges` для частичных и `formal_charges` для формальных зарядов. Отсутствующие массивы данных могут быть пустыми. Поле `cell` содержит `origin` и три `vectors` в Å или `null`.

## Реализовать API 1

Собирай автономный модуль wasm32 без импортов, включая WASI. Экспортируй линейную память `memory` и четыре функции из примера. `molviz_api_version` возвращает 1. `molviz_manifest` возвращает JSON в UTF-8. Хост записывает вход в буфер, полученный у `molviz_alloc`, и вызывает `molviz_run`. Для манифеста и результата упакуй адрес в старшие 32 бита, длину в байтах в младшие. Оставь буферы доступными после возврата. Каждый запуск получает новый экземпляр.

В манифесте укажи `id` из 1–64 символов `a-z`, `0-9`, `-` и `_`, непустые `name` и `version` длиной до 64 символов и `kind`. Для `import` и `export` обязательно поле `extension` из 1–16 латинских букв и цифр без точки. Версию расширения меняй при обновлении. Используй прежний `id` только для замены того же модуля.

Сохрани этот пример как `module.rs`. Он выгружает координаты в CSV. Для собственной команды замени манифест и обработку данных в `molviz_run`.

```rust
const META: &str = r#"{"id":"coordinates-csv","name":"Coordinates CSV","version":"1.0","kind":"export","input":"xyz","extension":"csv"}"#;

fn packed(bytes: &[u8]) -> u64 {
    ((bytes.as_ptr() as u64) << 32) | bytes.len() as u64
}

#[unsafe(no_mangle)]
pub extern "C" fn molviz_api_version() -> i32 { 1 }

#[unsafe(no_mangle)]
pub extern "C" fn molviz_manifest() -> u64 { packed(META.as_bytes()) }

#[unsafe(no_mangle)]
pub extern "C" fn molviz_alloc(len: u32) -> u32 {
    vec![0u8; len as usize].leak().as_mut_ptr() as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn molviz_run(ptr: u32, len: u32) -> u64 {
    // The host passes the buffer returned by molviz_alloc.
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let xyz = std::str::from_utf8(bytes).unwrap();
    let mut out = String::from("atom,element,x_A,y_A,z_A\n");
    for (i, row) in xyz.lines().skip(2).enumerate() {
        let fields = row.split_whitespace().take(4).collect::<Vec<_>>();
        out.push_str(&format!("{},{}\n", i + 1, fields.join(",")));
    }
    packed(out.into_bytes().leak())
}
```

Соблюдай лимиты. Файл модуля занимает до 2 МиБ, манифест до 8 КиБ, вход и выход до 8 МиБ каждый, вид до 64 КиБ, память до 32 МиБ. Избегай неограниченных циклов. Модуль работает только с переданными данными, без сети, файловой системы и окон.

## Собрать и проверить

```sh
rustup target add wasm32-unknown-unknown
rustc --edition 2024 --target wasm32-unknown-unknown --crate-type cdylib -C opt-level=s -C strip=symbols module.rs -o module.wasm
```

1. В **Settings → Modules** включи **WebAssembly extensions**, нажми **Install .wasm…** и выбери файл. Сверь ID, тип и версию перед **Install** или **Replace**. Нажми **Apply**.
2. Для примера открой XYZ из двух атомов водорода с координатами `0 0 0` и `0 0 0.74`. Выбери **Coordinates CSV** в форматах экспорта. Проверь заголовок, две строки, нумерацию 1 и 2 и последнюю координату 0.74 Å с учётом точности вывода.
3. Для своей команды проверь известный ответ, отсутствующие необязательные данные и повторный запуск после перезапуска приложения. Для чтения проверь повреждённый файл, для преобразования возврат к исходнику через **Back**. Для чисел сравни результат с ожидаемым в тех же единицах.
4. Передай пользователю исходник, собранный файл, команду установки и результаты выполненных проверок. Если запуск в Molviz был недоступен, явно укажи это.
