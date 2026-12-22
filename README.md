# «Штаб» — статус всех ИИ Максима

Маленькое нативное Android-приложение на **Rust + Slint** (NativeActivity,
без WebView и без Java-кода). Дизайн — чёрно-белый пиксельный halftone,
как «Свеча»/«Тушь»: точечная шапка со сканирующей линией, мигающий курсор,
каскадное появление карточек, самописные пиксельные иконки 12×12.

## Что внутри (v1.1.0, 2026-12-22)

- Карточки всех ИИ: Скиф, GLM (Zhipu), Groq, Cloudflare Workers AI,
  SambaNova, GigaChat, OpenRouter, Cohere, NVIDIA NIM, DeepSeek, Codex.
  У каждой: статус, модель, пояснение, лимиты.
- Кнопка **«Проверить всех»**: приложение само пингует API-хосты моделей
  с телефона (TCP на 443, время ответа в мс). Ключей моделей в приложении
  нет и не будет — пингу они не нужны.
- **История проверок** на устройстве (внутренняя память приложения,
  последние 50, время по Чите).
- **Обновление внутри приложения** (v1.1.0): кнопка «Проверить обновление»
  читает манифест из Google Drive, скачивает APK и ставит через
  PackageInstaller-сессию (Java-классы Updater/InstallReceiver, вызов из
  Rust по JNI). Канал: `shtab.apk` fileId `1xn91xSE3QqANfTGJO1a2-8aVJE4RYVym`,
  `shtab-update.json` fileId `1GUMl6Zyo5IwUDhkYTyNnkro0SVxTPM5z`, оба
  anyone/reader. Новая версия: поднять versionCode в манифесте приложения
  и в `VERSION_CODE` в src/lib.rs, собрать, заменить содержимое обоих
  файлов Drive через `files update --upload`, в манифесте новый versionCode.
- Статусы от Скифа в v1 — честно подписанный снимок от 22.12.2026,
  встроенный в приложение. Код чтения живого JSON уже есть
  (`fetch_statuses` в `src/lib.rs`), осталось вшить `STATUS_URL`.

## Следующий шаг: живые статусы от Скифа

Как канал обновлений «Свечи»: Скиф проверяет модели со своей стороны и
публикует `shtab-status.json` в Google Drive Максима с доступом по ссылке
(формат — `status-snapshot.json` рядом). Максим подтверждает доступ по
ссылке, Скиф вшивает URL манифеста в `STATUS_URL`, пересобирает APK —
дальше статусы в приложении обновляются сами при каждой проверке.

## Сборка

```bash
./build.sh   # результат: shtab.apk
```

- Rust: `~/workspace/rust-toolchain` (общий, тот же, что у «Свечи» на Rust).
- Android SDK/NDK/JDK: `~/workspace/android-toolchain`
  (build-tools 34.0.0, platform android-34, NDK r27c).
- Таргет v1: только `aarch64-linux-android` (телефон Максима), чтобы
  первая компиляция Slint не удваивалась; `FULL=1 ./build.sh` добавляет
  `armv7-linux-androideabi`. Линкеры в `.cargo/config.toml`, для cc-крейтов
  (ring) в build.sh заданы CC/AR/RANLIB из NDK, для Slint — ANDROID_HOME
  и ANDROID_JAR, без них сборка падает.
- Упаковка вручную: aapt2 + zip + zipalign + apksigner, без Gradle.
  Java-кода нет (`android:hasCode="false"`), точка входа —
  `android_main` в `src/lib.rs`.

Пакет: `com.maxim.shtab`, версия 1.1.0 (versionCode 4), minSdk 26, targetSdk 34.

## Краш v1.0 и фикс (2026-12-22)

Первая версия падала при запуске с `UnsatisfiedLinkError: cannot locate
symbol _ZNSt6__ndk113__hash_memoryEPKvm`: Skia внутри Slint 1.19 собрана
более новым libc++, чем NDK r27, и символа `std::__ndk1::__hash_memory`
нет ни в системе, ни в `libc++_shared.so` из NDK. В `src/lib.rs` добавлен
shim под этим именем (детерминированный хэш), библиотека кладётся в APK
без сжатия (`zip -0`, `zipalign -p`), в манифесте `extractNativeLibs="true"`,
panic hook пишет причину в logcat (тег `Shtab`) и `crash.log`. Тот же фикс
передан в чат Rust-«Свечи» — у неё был тот же краш.

## Подпись

- `signing/shtab.keystore` + `signing/password.txt` — ключ подписи.
  Не терять: обновления должны подписываться тем же ключом.
