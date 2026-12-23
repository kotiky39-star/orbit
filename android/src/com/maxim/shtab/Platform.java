package com.maxim.shtab;

import android.app.Activity;
import android.app.AlarmManager;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;
import android.os.SystemClock;
import android.view.View;
import android.widget.Toast;

/**
 * Мост к Android для Rust/Slint: буфер обмена, статус-бар, тип сети,
 * фоновая проверка с уведомлениями. Ключей моделей здесь нет.
 */
public final class Platform {
    static final String PREFS = "orbit_monitor";
    static final String CHANNEL = "orbit_status";
    private static final long INTERVAL_MS = 60L * 60L * 1000L; // раз в час

    private Platform() {}

    public static void copyText(final Activity activity, final String text) {
        activity.runOnUiThread(new Runnable() {
            @Override public void run() {
                ClipboardManager cm = (ClipboardManager)
                        activity.getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("Orbit", text));
                    Toast.makeText(activity, "Скопировано", Toast.LENGTH_SHORT).show();
                }
            }
        });
    }

    /** Светлая тема: тёмные иконки статус-бара, иначе их не видно на бумаге. */
    public static void setLightStatusBar(final Activity activity, final boolean light) {
        activity.runOnUiThread(new Runnable() {
            @Override public void run() {
                View decor = activity.getWindow().getDecorView();
                int flags = decor.getSystemUiVisibility();
                if (light) {
                    flags |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
                } else {
                    flags &= ~View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
                }
                decor.setSystemUiVisibility(flags);
            }
        });
    }

    /**
     * Тип сети для сравнения Wi-Fi/мобильной/VPN в истории:
     * 0 = нет сети или не определена, 1 = Wi-Fi, 2 = мобильная,
     * 3 = VPN (подложка неизвестна), 4 = VPN поверх Wi-Fi,
     * 5 = VPN поверх мобильной, 6 = другая сеть.
     */
    public static int networkKind(Activity activity) {
        try {
            ConnectivityManager cm = (ConnectivityManager)
                    activity.getSystemService(Context.CONNECTIVITY_SERVICE);
            if (cm == null) return 0;
            Network net = cm.getActiveNetwork();
            if (net == null) return 0;
            NetworkCapabilities caps = cm.getNetworkCapabilities(net);
            if (caps == null) return 0;
            boolean wifi = caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI);
            boolean cell = caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR);
            if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) {
                // Подложка VPN: другая сеть с интернетом без VPN-транспорта.
                for (Network other : cm.getAllNetworks()) {
                    if (other.equals(net)) continue;
                    NetworkCapabilities oc = cm.getNetworkCapabilities(other);
                    if (oc == null
                            || oc.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
                            || !oc.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)) {
                        continue;
                    }
                    if (oc.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) wifi = true;
                    if (oc.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) cell = true;
                }
                if (wifi) return 4;
                if (cell) return 5;
                return 3;
            }
            if (wifi) return 1;
            if (cell) return 2;
            return 6;
        } catch (RuntimeException e) {
            return 0;
        }
    }

    /** Итог ручной проверки для виджета, чтобы он не ждал фоновую. */
    public static void recordCheck(Activity activity, String summary, int ok, int total) {
        String when = new java.text.SimpleDateFormat("dd.MM HH:mm", java.util.Locale.US)
                .format(new java.util.Date());
        prefs(activity).edit()
                .putString("last_summary", summary)
                .putString("last_when", when)
                .putInt("last_ok", ok)
                .putInt("last_total", total)
                .putLong("last_at", System.currentTimeMillis())
                .putString("last_source", "ручная проверка")
                .apply();
        OrbitWidget.refreshAll(activity);
    }

    static SharedPreferences prefs(Context context) {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    /** Лог переходов фоновой проверки для журнала инцидентов в Rust. */
    public static String monitorIncidents(Activity activity) {
        String log = prefs(activity).getString("incident_log", "");
        return log == null ? "" : log;
    }

    static boolean monitorEnabled(Context context) {
        return prefs(context).getBoolean("enabled", false);
    }

    public static void setMonitor(Activity activity, boolean enabled) {
        prefs(activity).edit().putBoolean("enabled", enabled).apply();
        if (enabled) {
            ensureChannel(activity);
            if (Build.VERSION.SDK_INT >= 33
                    && activity.checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                            != PackageManager.PERMISSION_GRANTED) {
                activity.requestPermissions(
                        new String[]{"android.permission.POST_NOTIFICATIONS"}, 41);
            }
            // Первая фоновая проверка через минуту: виджет и состояния
            // заполнятся сразу, а не через час.
            schedule(activity, 60L * 1000L);
            Toast.makeText(activity,
                    "Фоновая проверка включена: раз в час, уведомления о падении и восстановлении. "
                            + "Тихие часы 23:00–08:00.",
                    Toast.LENGTH_LONG).show();
        } else {
            cancel(activity);
            Toast.makeText(activity, "Фоновая проверка выключена", Toast.LENGTH_SHORT).show();
        }
    }

    static void ensureChannel(Context context) {
        NotificationManager nm = (NotificationManager)
                context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm != null && nm.getNotificationChannel(CHANNEL) == null) {
            NotificationChannel ch = new NotificationChannel(
                    CHANNEL, "Статус ИИ", NotificationManager.IMPORTANCE_DEFAULT);
            ch.setDescription("Падение и восстановление рабочих ИИ");
            nm.createNotificationChannel(ch);
        }
    }

    private static PendingIntent alarmIntent(Context context) {
        Intent intent = new Intent(context, MonitorReceiver.class);
        return PendingIntent.getBroadcast(context, 7, intent,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    static void schedule(Context context) {
        schedule(context, INTERVAL_MS);
    }

    static void schedule(Context context, long firstDelayMs) {
        AlarmManager am = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        if (am == null) return;
        // Неточный повторяющийся будильник: без разрешения на точные алармы,
        // система сама группирует пробуждения. MIUI может задерживать фон.
        am.setInexactRepeating(AlarmManager.ELAPSED_REALTIME_WAKEUP,
                SystemClock.elapsedRealtime() + firstDelayMs, INTERVAL_MS,
                alarmIntent(context));
    }

    private static void cancel(Context context) {
        AlarmManager am = (AlarmManager) context.getSystemService(Context.ALARM_SERVICE);
        if (am != null) am.cancel(alarmIntent(context));
    }
}
