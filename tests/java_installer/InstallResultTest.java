package com.maxim.shtab;

/** Runs with a host JDK 8+; does not launch Android or install a package. */
public final class InstallResultTest {
    private static void check(boolean yes, String message) {
        if (!yes) throw new AssertionError(message);
    }
    public static void main(String[] args) {
        String own = "com.maxim.shtab";
        check(InstallResult.isNewerSelf(own, 5, own, 6), "newer self");
        check(!InstallResult.isNewerSelf(own, 5, "example.other", 6), "another package");
        check(!InstallResult.isNewerSelf(own, 5, own, 5), "same version");
        check(!InstallResult.isNewerSelf(own, 5, own, 4), "older version");
        check(!InstallResult.isNewerSelf(own, 5, null, 6), "missing identity");
        check(!InstallResult.isNewerSelf(own, -1, own, 6), "unknown current version");
        check(InstallResult.isNewerSelf(own, 0x7fff_ffffL, own, 0x1_0000_0000L), "full version code");
        int[] cleaned = {0};
        try (InstallResult.PendingSession guard = new InstallResult.PendingSession(() -> cleaned[0]++)) {
            guard.committed();
        }
        check(cleaned[0] == 0, "do not abandon accepted commit");
        try {
            try (InstallResult.PendingSession guard = new InstallResult.PendingSession(() -> cleaned[0]++)) {
                throw new IllegalStateException("interrupted before commit");
            }
        } catch (IllegalStateException ex) { check(ex.getMessage().contains("before commit"), "preserve error"); }
        check(cleaned[0] == 1, "abandon partial session");
        InstallResult.PendingSession guard = new InstallResult.PendingSession(() -> cleaned[0]++);
        guard.close(); guard.close();
        check(cleaned[0] == 2, "idempotent cleanup");
        int[] launched = {0};
        check(InstallResult.requestConfirmation(() -> launched[0]++) == InstallResult.Confirmation.LAUNCHED
              && launched[0] == 1, "launch confirmation exactly once");
        check(InstallResult.requestConfirmation(null) == InstallResult.Confirmation.MISSING, "no intent");
        check(InstallResult.requestConfirmation(() -> { throw new SecurityException("blocked"); })
              == InstallResult.Confirmation.UNAVAILABLE, "blocked confirmation");
        check("package:com.maxim.shtab".equals(InstallResult.unknownSourcesUri(own)),
              "unknown-sources settings uri for own package");
        check(MonitorLogic.quietHours(23) && MonitorLogic.quietHours(3)
              && !MonitorLogic.quietHours(8) && !MonitorLogic.quietHours(22),
              "quiet hours 23-08");
        check(MonitorLogic.allDown(0, 3) && !MonitorLogic.allDown(1, 3)
              && !MonitorLogic.allDown(0, 0), "all-down is phone network");
        java.util.TimeZone.setDefault(java.util.TimeZone.getTimeZone("America/Los_Angeles"));
        long reset = java.time.Instant.parse("2026-12-23T00:00:00Z").toEpochMilli();
        check(MonitorLogic.dueResetDay(reset - 1, "22.12.2026") == null, "before 09:00 UTC+9");
        check("23.12.2026".equals(MonitorLogic.dueResetDay(reset, "22.12.2026")), "at reset");
        check("23.12.2026".equals(MonitorLogic.dueResetDay(reset + 2 * 3600000, "")), "late alarm");
        check(MonitorLogic.dueResetDay(reset + 2 * 3600000, "23.12.2026") == null, "no repeat");
        check("23.12.2026 09:00".equals(MonitorLogic.journalTime(reset)), "incident in UTC+9 time");
        check("a\nb".equals(MonitorLogic.joinTransitions(
              java.util.Arrays.asList("a", "b"))), "grouped notification text");
        check(MonitorLogic.stale(1000, 1000 + 4L * 3600 * 1000)
              && !MonitorLogic.stale(1000, 1000 + 3600 * 1000)
              && !MonitorLogic.stale(0, 999999999L), "widget stale mark");
        System.out.println("PASS: archive identity and version (7 cases); accepted commit, interrupted/once-only cleanup, prompt launched/missing/blocked; monitor quiet/all-down/reset/grouping/stale");
    }
}
