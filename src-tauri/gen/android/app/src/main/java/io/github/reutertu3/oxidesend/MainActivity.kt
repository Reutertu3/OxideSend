package io.github.reutertu3.oxidesend

import android.content.Intent
import android.graphics.Color
import android.net.wifi.WifiManager
import android.os.Bundle
import android.view.View
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  private var multicast: WifiManager.MulticastLock? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT), SystemBarStyle.dark(Color.TRANSPARENT))
    super.onCreate(savedInstanceState)
    window.decorView.setBackgroundColor(Color.parseColor("#2a2a23"))
    ViewCompat.setOnApplyWindowInsetsListener(findViewById<View>(android.R.id.content)) { view, insets ->
      val types = WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime()
      val bars = insets.getInsets(types)
      view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
      WindowInsetsCompat.CONSUMED
    }
    // Android drops multicast packets, and with them device discovery, unless an app holds this lock.
    val wifi = applicationContext.getSystemService(WIFI_SERVICE) as WifiManager
    multicast = wifi.createMulticastLock("oxidesend").apply { acquire() }
  }

  override fun onDestroy() {
    multicast?.release()
    super.onDestroy()
  }

  override fun onWebViewCreate(webView: WebView) {
    webView.addJavascriptInterface(Bridge(), "OxideAndroid")
  }

  inner class Bridge {
    private var busy = false

    @JavascriptInterface
    fun setBusy(now: Boolean) {
      if (now == busy) return
      val service = Intent(this@MainActivity, TransferService::class.java)
      try {
        if (now) startService(service) else stopService(service)
        busy = now
      } catch (_: IllegalStateException) {
        // Not allowed from the background; the next update after returning tries again.
      }
    }
  }
}