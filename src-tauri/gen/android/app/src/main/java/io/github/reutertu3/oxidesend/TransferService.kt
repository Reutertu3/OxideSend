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

/** Keeps the process, CPU and Wi-Fi awake during a transfer, so long ones survive a locked screen. */
class TransferService : Service() {
  private lateinit var cpu: PowerManager.WakeLock
  private lateinit var wifi: WifiManager.WifiLock

  override fun onBind(intent: Intent?): IBinder? = null

  @Suppress("DEPRECATION") // The replacement mode only works while the screen is on.
  override fun onCreate() {
    super.onCreate()
    val channel = NotificationChannel("transfers", "Transfers", NotificationManager.IMPORTANCE_LOW)
    getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
    val notification = Notification.Builder(this, "transfers")
      .setSmallIcon(android.R.drawable.stat_sys_upload)
      .setContentTitle("Transferring files")
      .setContentIntent(open)
      .build()
    startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
    cpu = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "oxidesend:transfer")
    cpu.acquire()
    wifi = applicationContext.getSystemService(WifiManager::class.java)
      .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "oxidesend:transfer")
    wifi.acquire()
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int) = START_NOT_STICKY

  override fun onDestroy() {
    cpu.release()
    wifi.release()
    super.onDestroy()
  }
}