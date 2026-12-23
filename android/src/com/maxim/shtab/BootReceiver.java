package com.maxim.shtab;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** После перезагрузки телефона вернуть часовой будильник фоновой проверки. */
public final class BootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        if (Intent.ACTION_BOOT_COMPLETED.equals(intent.getAction())
                && Platform.monitorEnabled(context)) {
            Platform.schedule(context);
        }
    }
}
