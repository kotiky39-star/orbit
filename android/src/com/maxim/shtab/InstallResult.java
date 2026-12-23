package com.maxim.shtab;

/** Android-independent cleanup and user-confirmation rules for one installer session. */
final class InstallResult {
    private InstallResult() {}

    /** Data URI экрана разрешения установки для своего пакета: package:<package>. */
    static String unknownSourcesUri(String packageName) {
        return "package:" + packageName;
    }

    // Signature and platform compatibility enforcement remain with Android.
    static boolean isNewerSelf(String currentPackage, long currentVersion,
                               String candidatePackage, long candidateVersion) {
        return currentPackage != null && !currentPackage.isEmpty()
                && currentPackage.equals(candidatePackage) && currentVersion >= 0
                && candidateVersion > currentVersion;
    }

    /** Keep staged data only after Android has accepted the commit. */
    static final class PendingSession implements AutoCloseable {
        private Runnable abandon;
        PendingSession(Runnable abandon) { this.abandon = abandon; }
        void committed() { abandon = null; }
        @Override public void close() {
            Runnable cleanup = abandon;
            abandon = null;
            if (cleanup != null) cleanup.run();
        }
    }

    enum Confirmation { LAUNCHED, MISSING, UNAVAILABLE }

    /** A missing/broken system prompt is not success and must not crash the receiver. */
    static Confirmation requestConfirmation(Runnable prompt) {
        if (prompt == null) return Confirmation.MISSING;
        try {
            prompt.run();
            return Confirmation.LAUNCHED;
        } catch (RuntimeException unavailable) {
            return Confirmation.UNAVAILABLE;
        }
    }
}
