# WebDAV в статической версии Molviz

В браузере **File → Open link…** принимает публичную ссылку Nextcloud вида `https://cloud.example.org/index.php/s/TOKEN` или `https://cloud.example.org/s/TOKEN`. Для защищённой ссылки заполните поле пароля. Для обычной папки WebDAV вставьте её полный HTTPS-адрес, например `https://cloud.example.org/remote.php/dav/files/USER/project/`, и укажите имя пользователя и пароль в отдельных полях. Поддерживаются пути установки с префиксом, например `/storage/`. Передавайте адрес папки сразу с конечным именем хоста, чтобы обойтись без перенаправления.

Molviz читает каталог с помощью `PROPFIND` и загружает файлы через `GET`. Запросы идут прямо с устройства к серверу. Если для разных сайтов сервер не разрешает [запросы CORS](https://developer.mozilla.org/en-US/docs/Web/HTTP/Guides/CORS), браузер не отдаст ответ приложению. При сетевой ошибке или запрете CORS Molviz попытается открыть кешированную копию, если вы уже работали с проектом.

## Как открыть данные без изменения сервера

1. В окне **Could not reach WebDAV** нажмите **Open share** для публичной ссылки Nextcloud. В открывшейся вкладке выберите скачивание папки в ZIP через меню Nextcloud. Открытие страницы папки позволяет серверу подготовить сеанс для скачивания. Для закрытой папки откройте её веб-интерфейс и скачайте нужные файлы или ZIP.
2. Вернитесь в Molviz, выберите **Open file or ZIP…** и укажите скачанный файл. Это также доступно через **File → Open file…**. Распаковывать проект не требуется.
3. Для расчёта ORCA сохраните вместе журнал и файлы `имя.hess`, `имя.001.hess` и т. д. В архиве сохраните их исходные имена и расположение. Откройте **Sections** или **Tools → Vibrational spectra**.

При отсутствии окна помощи проверьте адрес и статус ответа. Сообщения HTTP 401 и 403 на самом `PROPFIND` указывают на проблемы с правами или реквизитами. При недоступной сети браузер может показать то же окно, что и при отказе CORS.

## Как разрешить прямой доступ

Администратор сервера WebDAV может разрешить конкретный источник приложения. Раскройте **Server settings for direct access** в окне ошибки и скопируйте значение Origin. Это схема, домен и порт, без пути и завершающего слеша. Для установки Nextcloud в `/storage/` настройте маршрут `/storage/public.php/webdav/` и его дочерние ресурсы. Для личных папок используется соответствующий маршрут `remote.php/dav/files/`. Сверьте адрес с [настройками WebDAV в Nextcloud](https://docs.nextcloud.com/server/latest/user_manual/en/files/access_webdav.html).

До проверки пароля обработайте предварительный запрос `OPTIONS` от разрешённого источника. Пример ответа для сайта `https://molviz.example.org` нужно адаптировать к адресу вашего визуализатора.

```http
HTTP/1.1 204 No Content
Access-Control-Allow-Origin: https://molviz.example.org
Access-Control-Allow-Methods: OPTIONS, PROPFIND, GET
Access-Control-Allow-Headers: Authorization, Depth, Content-Type, Range
Vary: Origin
```

Сохраните проверку прав на `PROPFIND` и `GET`. Добавляйте следующие заголовки к их ответам, включая `207 Multi-Status`, `200 OK`, `206 Partial Content` и ошибки. Если заголовок `Vary` уже есть, дополните его значением `Origin`.

```http
Access-Control-Allow-Origin: https://molviz.example.org
Access-Control-Expose-Headers: Content-Range, Content-Length, Content-Encoding, ETag
Vary: Origin
```

Используйте список доверенных источников. Не отражайте произвольное значение заголовка `Origin`. Не требуйте cookies для работы DAV. Molviz передаёт Basic Authorization только по выбранному адресу, запрещает перенаправления запросов DAV и не включает пароль в ссылку скачивания.

### Проверка

Проверьте оба варианта предварительного запроса из терминала. В Windows используйте `curl.exe`. Подставьте реальный адрес приложения и адрес папки.

```sh
curl -i -X OPTIONS 'https://cloud.example.org/storage/public.php/webdav/' -H 'Origin: https://molviz.example.org' -H 'Access-Control-Request-Method: PROPFIND' -H 'Access-Control-Request-Headers: authorization,depth,content-type'
curl -i -X OPTIONS 'https://cloud.example.org/storage/public.php/webdav/' -H 'Origin: https://molviz.example.org' -H 'Access-Control-Request-Method: GET' -H 'Access-Control-Request-Headers: authorization,range'
```

Ожидается ответ 2xx с разрешённым Origin, методами и заголовками, без перехода на форму входа. Затем повторите **File → Open link…** и в сетевой панели браузера проверьте `PROPFIND` и `GET`. Для просмотра больших траекторий полезна поддержка `Range` с корректным `Content-Range`.

Пароль действует только в текущем подключении. Метаданные проекта, публичная ссылка или имя пользователя и загруженные файлы могут сохраняться локально для повторного открытия. На общем устройстве учитывайте это при работе с закрытыми расчётами.
