package com.maxim.shtab;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.widget.RemoteViews;

/** Виджет: итог последней фоновой проверки, тап открывает Orbit. */
public final class OrbitWidget extends AppWidgetProvider {
    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        for (int id : ids) {
            manager.updateAppWidget(id, views(context));
        }
    }

    static void refreshAll(Context context) {
        AppWidgetManager manager = AppWidgetManager.getInstance(context);
        int[] ids = manager.getAppWidgetIds(
                new ComponentName(context, OrbitWidget.class));
        for (int id : ids) {
            manager.updateAppWidget(id, views(context));
        }
    }

    private static RemoteViews views(Context context) {
        SharedPreferences prefs = Platform.prefs(context);
        String summary = prefs.getString("last_summary", null);
        String when = prefs.getString("last_when", "");
        String source = prefs.getString("last_source", "");
        int ok = prefs.getInt("last_ok", -1);
        int total = prefs.getInt("last_total", 3);
        boolean stale = MonitorLogic.stale(
                prefs.getLong("last_at", 0), System.currentTimeMillis());
        RemoteViews rv = new RemoteViews(context.getPackageName(), R.layout.orbit_widget);
        rv.setTextViewText(R.id.widget_title, "Orbit");
        rv.setTextViewText(R.id.widget_count,
                summary == null || ok < 0 ? "—" : ok + " / " + total);
        rv.setTextViewText(R.id.widget_body, summary == null
                ? "Нажми «Проверить» в Orbit или включи фоновую проверку в сведениях"
                : summary);
        rv.setTextViewText(R.id.widget_meta, summary == null ? ""
                : when + (source == null || source.isEmpty() ? "" : " · " + source)
                        + (stale ? " · данные устарели" : ""));
        Intent open = context.getPackageManager()
                .getLaunchIntentForPackage(context.getPackageName());
        if (open != null) {
            rv.setOnClickPendingIntent(R.id.widget_root, PendingIntent.getActivity(
                    context, 9, open,
                    PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE));
        }
        return rv;
    }
}
