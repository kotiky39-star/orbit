package com.maxim.shtab;

import android.app.Activity;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.util.Log;
import android.widget.Toast;

import java.io.File;
import java.io.FileInputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * Установка скачанного APK через PackageInstaller-сессию.
 * Вызывается из Rust по JNI после скачивания обновления.
 * Тот же способ, что в «Свече»: установщик MIUI зависал на обычном intent.
 */
public final class Updater {
    private Updater() {}

    public static void install(final Activity activity, final String path) {
        new Thread(new Runnable() {
            @Override public void run() {
            try {
                File apk = new File(path);
                PackageInstaller installer =
                        activity.getPackageManager().getPackageInstaller();
                PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                        PackageInstaller.SessionParams.MODE_FULL_INSTALL);
                params.setAppPackageName(activity.getPackageName());
                int sessionId = installer.createSession(params);
                PackageInstaller.Session session = installer.openSession(sessionId);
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
                session.close();
                Log.i("Shtab", "update session committed: " + sessionId);
            } catch (Exception e) {
                Log.e("Shtab", "update install failed", e);
                final String msg = e.getMessage();
                activity.runOnUiThread(new Runnable() {
                    @Override public void run() {
                        Toast.makeText(activity,
                                "Не удалось начать установку: " + msg,
                                Toast.LENGTH_LONG).show();
                    }
                });
            }
            }
        }, "shtab-updater").start();
    }
}
