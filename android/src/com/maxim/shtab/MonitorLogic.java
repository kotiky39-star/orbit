package com.maxim.shtab;

import java.util.List;

/** Чистые правила фоновой проверки: тестируются на хосте без Android. */
final class MonitorLogic {
    private MonitorLogic() {}

    /** Тихие часы 23:00–08:00: уведомления молчат, журнал пишется. */
    static boolean quietHours(int hour) {
        return hour >= 23 || hour < 8;
    }

    /**
     * Отсутствие ответов с устройства не указывает причину и не доказывает
     * изменение состояния каждого сервиса.
     */
    static boolean allDown(int ok, int total) {
        return total > 0 && ok == 0;
    }

    /** The day marker is 00:00 UTC (09:00 UTC+9), independent of the handset zone.
     * An inexact Android alarm can run later than 09:59. Preserve the old day
     * stamp format so an upgrade does not duplicate today's reminder. */
    static String dueResetDay(long nowMs, String lastDay) {
        java.time.ZonedDateTime utc9 = java.time.Instant.ofEpochMilli(nowMs)
                .atZone(java.time.ZoneOffset.ofHours(9));
        if (utc9.getHour() < 9) return null;
        String today = java.time.format.DateTimeFormatter.ofPattern("dd.MM.yyyy", java.util.Locale.ROOT)
                .format(utc9);
        return today.equals(lastDay) ? null : today;
    }

    /** Manual and background history share UTC+9; quiet hours stay local. */
    static String journalTime(long nowMs) {
        return java.time.format.DateTimeFormatter.ofPattern("dd.MM.yyyy HH:mm", java.util.Locale.ROOT)
                .withZone(java.time.ZoneOffset.ofHours(9)).format(java.time.Instant.ofEpochMilli(nowMs));
    }

    /** Все переходы одной проверки — одним уведомлением, а не штормом. */
    static String joinTransitions(List<String> transitions) {
        StringBuilder out = new StringBuilder();
        for (String t : transitions) {
            if (out.length() > 0) out.append('\n');
            out.append(t);
        }
        return out.toString();
    }

    /** Виджет честно помечает устаревшие данные. */
    static boolean stale(long lastAtMs, long nowMs) {
        return lastAtMs > 0 && nowMs - lastAtMs > 3L * 60L * 60L * 1000L;
    }
}
