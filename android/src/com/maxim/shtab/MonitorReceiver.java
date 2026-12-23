package com.maxim.shtab;

import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.util.Log;

import java.net.InetSocketAddress;
import java.net.Socket;
import java.text.SimpleDateFormat;
import java.util.Calendar;
import java.util.Date;
import java.util.Locale;

/**
 * Часовая фоновая проверка трёх рабочих бесплатных хостов.
 * Уведомление только при смене состояния (упал / восстановился),
 * ночью 23:00–08:00 молчит. Один повтор при неудаче против ложных падений.
 */
public final class MonitorReceiver extends BroadcastReceiver {
    private static final String[][] HOSTS = {
            {"glm", "GLM · Zhipu", "open.bigmodel.cn"},
            {"groq", "Groq", "api.groq.com"},
            {"cloudflare", "Cloudflare Workers AI", "api.cloudflare.com"},
    };

    @Override
    public void onReceive(final Context context, Intent intent) {
        if (!Platform.monitorEnabled(context)) return;
        final PendingResult pending = goAsync();
        new Thread(new Runnable() {
            @Override public void run() {
                try {
                    check(context.getApplicationContext());
                } catch (RuntimeException e) {
                    Log.w("Shtab", "monitor failed", e);
                } finally {
                    pending.finish();
                }
            }
        }, "orbit-monitor").start();
    }

    private static boolean reachable(String host) {
        for (int attempt = 0; attempt < 2; attempt++) {
            Socket socket = new Socket();
            try {
                socket.connect(new InetSocketAddress(host, 443), 4000);
                return true;
            } catch (Exception e) {
                if (attempt == 0) {
                    try { Thread.sleep(2000); } catch (InterruptedException ie) {
                        Thread.currentThread().interrupt();
                        return false;
                    }
                }
            } finally {
                try { socket.close(); } catch (Exception ignored) {}
            }
        }
        return false;
    }

    private static void check(Context context) {
        SharedPreferences prefs = Platform.prefs(context);
        int hour = Calendar.getInstance().get(Calendar.HOUR_OF_DAY);
        boolean quiet = MonitorLogic.quietHours(hour);
        boolean[] up = new boolean[HOSTS.length];
        StringBuilder summary = new StringBuilder();
        int ok = 0;
        for (int i = 0; i < HOSTS.length; i++) {
            up[i] = reachable(HOSTS[i][2]);
            if (up[i]) ok++;
            if (summary.length() > 0) summary.append(" · ");
            summary.append(HOSTS[i][1].split(" ")[0]).append(up[i] ? " ✓" : " ✗");
        }
        String when = new SimpleDateFormat("dd.MM HH:mm", Locale.US).format(new Date());
        prefs.edit()
                .putString("last_summary", summary.toString())
                .putString("last_when", when)
                .putInt("last_ok", ok)
                .putInt("last_total", HOSTS.length)
                .putLong("last_at", System.currentTimeMillis())
                .putString("last_source", "фоновая проверка")
                .apply();
        OrbitWidget.refreshAll(context);

        java.util.List<String> transitions = new java.util.ArrayList<String>();
        if (MonitorLogic.allDown(ok, HOSTS.length)) {
            // Ни один хост не ответил: похоже, сеть телефона (глушилки),
            // а не легли все ИИ. Состояния сервисов не трогаем.
            if (!prefs.getBoolean("all_down", false)) {
                prefs.edit().putBoolean("all_down", true).apply();
                transitions.add("Ни один ИИ не отвечает с телефона — похоже, нет сети или глушилки");
            }
        } else {
            if (prefs.getBoolean("all_down", false)) {
                prefs.edit().putBoolean("all_down", false).apply();
                transitions.add("Сеть телефона снова отвечает");
            }
            for (int i = 0; i < HOSTS.length; i++) {
                String key = "up_" + HOSTS[i][0];
                boolean known = prefs.contains(key);
                boolean was = prefs.getBoolean(key, true);
                if ((!known && !up[i]) || (known && was != up[i])) {
                    // Переход — в журнал инцидентов (и ночью тоже, молчит
                    // только уведомление). Формат читает Rust: дата, имя, 0/1.
                    logIncident(prefs, HOSTS[i][1], up[i]);
                }
                if (known && was != up[i]) {
                    transitions.add(up[i]
                            ? HOSTS[i][1] + " снова на связи"
                            : HOSTS[i][1] + " перестал отвечать с телефона");
                }
                prefs.edit().putBoolean(key, up[i]).apply();
            }
        }

        // Сброс лимита Cloudflare в 09:00 по Чите — одно напоминание в день,
        // только если фоновая проверка включена (этот код иначе не запустится).
        String today = new SimpleDateFormat("dd.MM.yyyy", Locale.US).format(new Date());
        if (MonitorLogic.resetDue(hour, prefs.getString("reset_day", ""), today)) {
            prefs.edit().putString("reset_day", today).apply();
            transitions.add("Лимит Cloudflare сбросился в 09:00: снова 10 000 нейронов на день");
        }

        if (!transitions.isEmpty() && quiet) {
            // Ночью молчим, утром — одна сводка вместо шторма.
            String pending = prefs.getString("pending_summary", "");
            if (pending == null) pending = "";
            String joined = MonitorLogic.joinTransitions(transitions);
            prefs.edit().putString("pending_summary",
                    pending.isEmpty() ? joined : pending + "\n" + joined).apply();
            return;
        }
        String pending = prefs.getString("pending_summary", "");
        if (pending != null && !pending.isEmpty() && !quiet) {
            transitions.add(0, "Пока были тихие часы:\n" + pending);
            prefs.edit().remove("pending_summary").apply();
        }
        if (!transitions.isEmpty()) {
            notify(context, MonitorLogic.joinTransitions(transitions));
        }
    }

    private static void logIncident(SharedPreferences prefs, String name, boolean up) {
        String when = new SimpleDateFormat("dd.MM.yyyy HH:mm", Locale.US).format(new Date());
        String log = prefs.getString("incident_log", "");
        if (log == null) log = "";
        StringBuilder out = new StringBuilder();
        String[] lines = log.isEmpty() ? new String[0] : log.split("\n");
        // Держим последние 60 переходов, журнал не растёт бесконечно.
        for (int i = Math.max(0, lines.length - 59); i < lines.length; i++) {
            out.append(lines[i]).append('\n');
        }
        out.append(when).append('\t').append(name).append('\t').append(up ? '1' : '0').append('\n');
        prefs.edit().putString("incident_log", out.toString()).apply();
    }

    private static void notify(Context context, String text) {
        Platform.ensureChannel(context);
        Intent open = context.getPackageManager()
                .getLaunchIntentForPackage(context.getPackageName());
        if (open == null) return;
        open.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        PendingIntent tap = PendingIntent.getActivity(context, 100, open,
                PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        Notification n = new Notification.Builder(context, Platform.CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_warning)
                .setContentTitle("Orbit")
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setContentIntent(tap)
                .setAutoCancel(true)
                .setOnlyAlertOnce(true)
                .build();
        NotificationManager nm = (NotificationManager)
                context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm != null) nm.notify(100, n);
    }
}
