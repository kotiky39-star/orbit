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
     * Ни один хост не ответил — это инцидент сети телефона (глушилки,
     * нет интернета), а не падение всех ИИ: состояния сервисов и журнал
     * по ним не трогаем, иначе восстановление даст ложные инциденты.
     */
    static boolean allDown(int ok, int total) {
        return total > 0 && ok == 0;
    }

    /** Сброс лимита Cloudflare в 09:00 по Чите: напомнить один раз в день. */
    static boolean resetDue(int hour, String lastDay, String today) {
        return hour == 9 && today != null && !today.equals(lastDay);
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
