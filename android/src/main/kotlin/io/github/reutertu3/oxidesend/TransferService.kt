package io.github.reutertu3.oxidesend

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.IBinder
import android.os.PowerManager

/**
 * Keeps the process running, so requests and messages arrive while the app is in the background. During a
 * transfer it also keeps the CPU and Wi-Fi awake, so long ones survive a locked screen.
 */
class TransferService : Service() {
  private lateinit var cpu: PowerManager.WakeLock
  private lateinit var wifi: WifiManager.WifiLock

  override fun onBind(intent: Intent?): IBinder? = null

  @Suppress("DEPRECATION") // The replacement mode only works while the screen is on.
  override fun onCreate() {
    super.onCreate()
    val channel = NotificationChannel("transfers", "Running in the background", NotificationManager.IMPORTANCE_LOW)
    getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    cpu = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "oxidesend:transfer")
    wifi = applicationContext.getSystemService(WifiManager::class.java)
      .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "oxidesend:transfer")
    // One release has to undo any number of acquires.
    cpu.setReferenceCounted(false)
    wifi.setReferenceCounted(false)
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val busy = intent?.getBooleanExtra("busy", false) ?: false
    val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
    val notification = Notification.Builder(this, "transfers")
      .setSmallIcon(if (busy) android.R.drawable.stat_sys_upload else android.R.drawable.stat_sys_upload_done)
      .setContentTitle(if (busy) "Transferring files" else "Ready to receive")
      .setContentIntent(open)
      .build()
    startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
    if (busy) {
      cpu.acquire()
      wifi.acquire()
    } else {
      release()
    }
    return START_NOT_STICKY
  }

  private fun release() {
    if (cpu.isHeld) cpu.release()
    if (wifi.isHeld) wifi.release()
  }

  override fun onDestroy() {
    release()
    super.onDestroy()
  }
}
