package com.maxim.shtab;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.provider.Settings;
import android.util.Log;
import android.widget.Toast;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;

/**
 * Установка скачанного APK через PackageInstaller-сессию.
 * Вызывается из Rust по JNI после скачивания обновления.
 * Тот же способ, что в «Свече»: установщик MIUI зависал на обычном intent.
 */
public final class Updater {
    private Updater() {}

    @SuppressWarnings("deprecation") // versionCode on API 26/27
    private static long archiveVersion(PackageInfo info) {
        return Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : (long) info.versionCode;
    }

    public static void install(final Activity activity, final String path) {
        new Thread(new Runnable() {
            @Override public void run() { prepare(activity, path); }
        }, "shtab-updater").start();
    }

    /** Открывает системный экран «Установка из неизвестных источников» для Orbit. UI-поток. */
    private static void requestInstallPermission(final Activity activity) {
        Intent intent = new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse(InstallResult.unknownSourcesUri(activity.getPackageName())));
        try {
            activity.startActivity(intent);
        } catch (ActivityNotFoundException | SecurityException e) {
            // Прошивка без этого экрана: общий список источников, затем карточка приложения.
            try {
                activity.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES));
            } catch (ActivityNotFoundException | SecurityException e2) {
                try {
                    activity.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                            Uri.parse(InstallResult.unknownSourcesUri(activity.getPackageName()))));
                } catch (ActivityNotFoundException | SecurityException e3) {
                    Log.w("Shtab", "no settings screen for install permission", e3);
                    Toast.makeText(activity,
                            "Открой настройки Android и разреши Orbit устанавливать приложения, затем нажми ещё раз",
                            Toast.LENGTH_LONG).show();
                }
            }
        }
    }

    // Only one worker owns the staged name. A later download may replace the
    // original path but cannot replace the exact archive inspected and streamed.
    private static synchronized void prepare(final Activity activity, final String path) {
        File claimed = null;
        try {
            if (!activity.getPackageManager().canRequestPackageInstalls()) {
                // Скачанный APK остаётся на месте: после разрешения повторное
                // нажатие в приложении ставит его без повторного скачивания.
                activity.runOnUiThread(new Runnable() {
                    @Override public void run() {
                        Toast.makeText(activity,
                                "Разреши установку и нажми ещё раз",
                                Toast.LENGTH_LONG).show();
                        requestInstallPermission(activity);
                    }
                });
                return;
            }
            File source = new File(path).getCanonicalFile();
            File dir = activity.getFilesDir().getCanonicalFile();
            if (!new File(dir, "shtab-update.apk").equals(source) || !source.isFile()) {
                throw new java.io.IOException("missing private update file");
            }
            File apk = new File(dir, ".orbit-installing.apk");
            Files.move(source.toPath(), apk.toPath(), StandardCopyOption.ATOMIC_MOVE,
                    StandardCopyOption.REPLACE_EXISTING);
            claimed = apk;
            PackageManager pm = activity.getPackageManager();
            PackageInfo installed = pm.getPackageInfo(activity.getPackageName(), 0);
            PackageInfo candidate = pm.getPackageArchiveInfo(apk.getPath(), 0);
            if (candidate == null || !InstallResult.isNewerSelf(activity.getPackageName(),
                    archiveVersion(installed), candidate.packageName, archiveVersion(candidate))) {
                activity.runOnUiThread(new Runnable() {
                    @Override public void run() {
                        Toast.makeText(activity, "Это не более новая версия данного приложения. Установка не начата.",
                                Toast.LENGTH_LONG).show();
                    }
                });
                return;
            }
            PackageInstaller installer = pm.getPackageInstaller();
            PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                    PackageInstaller.SessionParams.MODE_FULL_INSTALL);
            params.setAppPackageName(activity.getPackageName());
            if (Build.VERSION.SDK_INT >= 31) {
                params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
            }
            int sessionId = installer.createSession(params);
            // Session.close() releases a handle; abandonSession() also removes
            // partially staged bytes if open/write/fsync/commit throws.
            try (InstallResult.PendingSession pendingSession =
                         new InstallResult.PendingSession(new Runnable() {
                             @Override public void run() { installer.abandonSession(sessionId); }
                         });
                 PackageInstaller.Session session = installer.openSession(sessionId)) {
                try (InputStream in = new FileInputStream(apk);
                     OutputStream out = session.openWrite("shtab.apk", 0, apk.length())) {
                    byte[] buf = new byte[65536];
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        out.write(buf, 0, n);
                    }
                    session.fsync(out);
                }
                Intent intent = new Intent(activity, InstallReceiver.class);
                PendingIntent pending = PendingIntent.getBroadcast(
                        activity, sessionId, intent,
                        PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_MUTABLE);
                session.commit(pending.getIntentSender());
                pendingSession.committed();
            }
            Log.i("Shtab", "update session committed: " + sessionId);
        } catch (Exception e) {
            Log.e("Shtab", "update install failed", e);
            activity.runOnUiThread(new Runnable() {
                @Override public void run() {
                    Toast.makeText(activity,
                            "Не удалось подготовить обновление. Текущая версия приложения не изменена.",
                            Toast.LENGTH_LONG).show();
                }
            });
        } finally {
            if (claimed != null && !claimed.delete()) {
                Log.w("Shtab", "could not clear private staged update file");
            }
        }
    }
}
