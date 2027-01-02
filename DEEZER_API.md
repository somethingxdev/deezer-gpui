# Методы Deezer в Reezer

Сверка на 2 января 2027 года. Проверены вызовы в [клиенте Reezer](src/deezer/) и сопоставлены с [deezer-client 0.2.0](https://docs.rs/crate/deezer-client/0.2.0/source/src/deezer/), [deezer-py 1.3.7](https://pypi.org/project/deezer-py/1.3.7/), [deezer-python 8.0.0](https://pypi.org/project/deezer-python/8.0.0/) и [описанием радио по треку в LavaSrc](https://github.com/topi314/LavaSrc/pull/243). У внутреннего шлюза `gw-light.php` нет доступного полного каталога. Список охватывает все вызовы Reezer и найденные в этих источниках альтернативы. Наличие метода в стороннем клиенте само по себе не подтверждает доступ к нему.

## Что изменилось

| Задача | Результат проверки |
| --- | --- |
| Радио по треку | `song.getSearchTrackMix` с `sng_id` и `start_with_input_track: true` вернул по 80 треков для `3135556` и `1109731`. Первый трек — исходный. Reezer сохраняет порядок сервера. Размер подборки может измениться. REST `/track/{id}/radio` и `/track/{id}/related` вернули ошибку 600. |
| Главный результат поиска | `deezer.pageSearch` уже возвращает `TOP_RESULT`. Для `Daft Punk` это артист, для `starboy` — трек, для `RAM daft punk` — альбом. Используем подсказку, если тип и ID соответствуют первой строке раздела. При пустом ответе (`daft pun`), несовпадении или замене раздела остаётся прежний выбор по названию. |
| Альбомы и топ артиста | `song.getListByAlbum` вернул все 14 треков альбома `302127` с токенами воспроизведения. `artist.getTopTrack` тоже возвращает токены. Пока токен действителен, можно пропустить `song.getData` перед запросом к медиасервису. При сбое загрузки списка остаётся REST. Токены не сохраняются в кэше страниц. |
| Повторный вход | `GATEWAY_ERROR` встретился при ошибке формата ответа на запрос с действующей гостевой сессией. Теперь обновление сессии из-за ошибки шлюза запускает только `VALID_TOKEN_REQUIRED`. Обновление лицензии обрабатывается отдельно. |

## Что использует Reezer

Внутренний шлюз: 29 методов. В колонке REST пути указаны относительно `https://api.deezer.com`.

| Назначение | `gw-light.php` | REST |
| --- | --- | --- |
| Вход, библиотека, история | `deezer.getUserData`, `deezer.pageProfile`, `song.getFavoriteIds`, `user.getSongsHistory` | — |
| Домашняя страница, Explore, новинки | `page.get` | `/chart/0/tracks` |
| Поиск, подсказки, подбор артистов | `deezer.pageSearch` | `/search/{track,artist,album,playlist}`, `/chart/0/artists`, `/chart/{genre}/tracks` |
| Артисты | `deezer.pageArtist`, `artist.getTopTrack` | `/artist/{id}` и разделы `/top`, `/albums`, `/playlists`, `/related`, `/radio`; `/genre` |
| Альбомы, треки, плейлисты | `song.getListByAlbum`, `song.getData`, `deezer.pagePlaylist`, `playlist.getSongs` | `/album/{id}`, `/album/{id}/tracks`, `/track/{id}`, `/track/isrc:{isrc}`, `/playlist/{id}` |
| Flow, миксы, радио | `radio.getUserRadio`, `smartTracklist.getSongs`, `radio.getSongs`, `song.getSearchTrackMix` | Радио артиста указано выше |
| Избранное | `favorite_song.add`, `favorite_song.remove`, `album.addFavorite`, `album.deleteFavorite`, `artist.addFavorite`, `artist.deleteFavorite`, `playlist.addFavorite`, `playlist.deleteFavorite` | — |
| Редактирование плейлистов | `playlist.create`, `playlist.update`, `playlist.addSongs`, `playlist.deleteSongs`, `playlist.updateOrder` | — |

Остальные обращения: вход через `www.deezer.com/login`, резервная биография из публичной страницы артиста, обложки с `dzcdn.net`, тексты через `auth.deezer.com/login/anonymous` и GraphQL `pipe.deezer.com/api`, воспроизведение через `media.deezer.com/v1/get_url` и выданные сервисом адреса. Доступность записи и формата определяет Deezer.

## Какие методы пока не используем

**Получили данные в гостевой сессии:**

| Метод | Применение и ограничения |
| --- | --- |
| `song.getListData` | Пакетное получение данных по ID. Кандидат для восстановления очереди из кэша. Сейчас загружаем данные текущего и следующего треков по необходимости, чтобы токены не истекали в длинной очереди. |
| `search.music` | С `output: TRACK` вернул пять треков с токенами. Для подсказок остаётся публичный поиск с коротким тайм-аутом, без передачи каждого фрагмента запроса в авторизованную сессию. |
| `album.getDiscography` | Возвращает дискографию. Перед заменой `/artist/{id}/albums` нужно сравнить гостевые участия, жанры и полноту страниц. |
| `deezer.pageTrack`, `artist.getData`, `album.getData`, `radio.getData` | Связанные альбомы и дополнительные сведения об исполнителе, издании и станции. Для карточки трека REST уже даёт BPM, ISRC и участников. |
| `deezer.pageAlbum` | В пробе с `nb: 500` около 1,22 МБ против 36 КБ у `song.getListByAlbum` для того же альбома. Для списка треков достаточно второго метода. |
| `/radio`, `/radio/{id}/tracks`, `/genre/{id}/radios` | Каталог радиостанций и подборки по жанрам. Хороший кандидат для отдельного раздела радио. |
| `/editorial/0/selection`, `/editorial/0/charts`, `/chart/0/albums`, `/chart/0/playlists` | Редакторские подборки и чарты по разделам. Сейчас главная и Explore следуют структуре `page.get`. |

**Проверены, но не подошли:**

- `/genre/{id}/artists` вернул одни и те же 22 ID в том же порядке для 0, 132, 152, 116, 129, 113 и 165. `/chart/{id}/artists` также совпал для 0, 132 и 152. Подбор артистов по жанрам остаётся на `/chart/{id}/tracks` с удалением повторов.
- `song.getSmartRadio` для артиста 27 вернул `GATEWAY_ERROR`, `/artist/27/radio` — 50 треков. `/radio/top` вернул ошибку, `/playlist/3155776842/radio` — логическое значение вместо списка. `/search/radio` и `/editorial/{id}/releases` в проверенных примерах дали пустые списки.
- `/user/me/history` и `/user/me/recommendations/tracks` требуют OAuth. Для истории используем `user.getSongsHistory`; гостю он требует вход. Источник достоверной длительности прослушивания не подтверждён.

**Встречаются в клиентах, доступ или эквивалентность не проверены:**

- `song.getLyrics`, `deezer.pageShow`, `episode.getData`, `/podcast`, `/episode`, `/search/podcast`, `/genre/{id}/podcasts`, `/chart/{id}/podcasts`. Тексты уже приходят через GraphQL. Подкасты и закладки эпизодов в плеере отсутствуют.
- `deezer.getChildAccounts`, `playlist.delete`, `log.listen`. Переключение семейных профилей, удаление плейлистов и отправка событий прослушивания не подключены. `log.listen` — запись событий, а не чтение статистики.
- REST `/user/{id}` и разделы библиотеки, Flow, подписок, радиостанций и рекомендаций; `/search`, `/search/user`, `/playlist/{id}/tracks`, `/album/upc:{upc}`, `/comment/{id}`, комментарии и подписчики альбомов, артистов и плейлистов.
- `/infos`, `/options`, `/genre/{id}`, `/radio/{id}`, `/radio/genres`, `/radio/lists`, `/editorial`, `/editorial/{id}`, сводный `/chart/{id}`.

## Повторная проверка

`env -u DEEZER_ARL cargo test --locked live_ -- --ignored --test-threads=1` запускает проверки чтения без пользовательского аккаунта в Linux. Обычные тесты проверяют в том числе отмену загрузки, неподходящие ответы, резервный REST и пропуск отдельного запроса токена. Запись в аккаунт и воспроизведение под реальной подпиской в эту сверку не входили.
