package io.github.reutertu3.oxidesend

import android.Manifest
import android.annotation.SuppressLint
import android.app.AlertDialog
import android.app.DownloadManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.graphics.drawable.Icon
import android.net.Uri
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.text.InputType
import android.view.KeyEvent
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.EditText
import android.widget.FrameLayout
import com.google.androidgamesdk.GameActivity
import kotlin.concurrent.thread
import kotlin.system.exitProcess

/** The interface is drawn in Rust. This class offers it the parts only Android can do. */
class MainActivity : GameActivity() {
  // Implemented in app/src/android.rs, which also calls the public functions below.
  private external fun onFiles(uris: Array<String>, names: Array<String>, sizes: LongArray, shared: Boolean)
  private external fun onText(tag: String, value: String)
  private external fun onBack()
  private external fun onInsets(left: Int, top: Int, right: Int, bottom: Int)
  private external fun onVisible(visible: Boolean)

  private lateinit var multicast: WifiManager.MulticastLock
  private val notifications by lazy { getSystemService(NotificationManager::class.java) }

  override fun onCreate(savedInstanceState: Bundle?) {
    super.onCreate(savedInstanceState)
    window.setDecorFitsSystemWindows(false)
    window.decorView.setOnApplyWindowInsetsListener { view, insets ->
      val bars = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout())
      onInsets(bars.left, bars.top, bars.right, bars.bottom)
      view.onApplyWindowInsets(insets)
    }
    // Android drops multicast packets, and with them device discovery, unless an app holds this lock.
    multicast = applicationContext.getSystemService(WifiManager::class.java).createMulticastLock("oxidesend")
    multicast.acquire()
    if (savedInstanceState == null) receive(intent)
    // Left over from a process that ended, so nobody could answer them.
    notifications.cancelAll()
    notifications.createNotificationChannel(
      NotificationChannel("news", "Requests and messages", NotificationManager.IMPORTANCE_HIGH),
    )
    if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 2)
  }

  override fun onResume() {
    super.onResume()
    onVisible(true)
  }

  override fun onPause() {
    onVisible(false)
    super.onPause()
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    receive(intent)
  }

  /** Takes what another app shares. */
  @Suppress("DEPRECATION") // The replacements need Android 13.
  private fun receive(intent: Intent) {
    // Reopening the app from the recents list repeats the old intent.
    if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
    val shared = when (intent.action) {
      Intent.ACTION_SEND -> listOf(intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM))
      Intent.ACTION_SEND_MULTIPLE -> intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
      else -> return
    }
    // Any app can start this. A file: address could make us send our own private key.
    val uris = shared.filterNotNull().filter { it.scheme == "content" }
    if (uris.isNotEmpty()) {
      report(uris, true)
    } else {
      intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.let { onText("message", it.toString()) }
    }
  }

  // The Rust event loop runs once per process and does not stop on request. Waiting for it, as
  // super.onDestroy() does, would freeze the app. Android starts a fresh process when needed.
  @SuppressLint("MissingSuperCall")
  override fun onDestroy() {
    notifications.cancelAll()
    exitProcess(0)
  }

  // GameActivity would swallow the back key.
  override fun dispatchKeyEvent(event: KeyEvent): Boolean {
    if (event.keyCode != KeyEvent.KEYCODE_BACK) return super.dispatchKeyEvent(event)
    if (event.action == KeyEvent.ACTION_UP) onBack()
    return true
  }

  fun showDownloads() = startActivity(Intent(DownloadManager.ACTION_VIEW_DOWNLOADS))

  fun leave() = runOnUiThread { moveTaskToBack(true) }

  /** Throws when the app is in the background, where Android forbids starting a service. */
  fun setService(background: Boolean, busy: Boolean) {
    val service = Intent(this, TransferService::class.java).putExtra("busy", busy)
    if (background || busy) startService(service) else stopService(service)
  }

  fun showNote(id: String, title: String, body: String, ask: Boolean) {
    val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
    val note = Notification.Builder(this, "news")
      .setSmallIcon(android.R.drawable.stat_sys_download_done)
      .setContentTitle(title)
      .setContentText(body)
      .setStyle(Notification.BigTextStyle().bigText(body))
      .setContentIntent(open)
      .setAutoCancel(true)
    if (ask) note.addAction(answer("decline", "Decline", id)).addAction(answer("accept", "Accept", id))
    notifications.notify(id, NEWS, note.build())
  }

  private fun answer(action: String, label: String, id: String): Notification.Action {
    // The address makes it a different PendingIntent for each request.
    val intent = Intent(action, Uri.fromParts("transfer", id, null), this, AnswerReceiver::class.java)
    val pending = PendingIntent.getBroadcast(this, 0, intent, PendingIntent.FLAG_IMMUTABLE)
    return Notification.Action.Builder(null as Icon?, label, pending).build()
  }

  fun hideNote(id: String) = notifications.cancel(id, NEWS)

  fun copyText(text: String) =
    getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("OxideSend", text))

  fun pickFiles() {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT)
      .addCategory(Intent.CATEGORY_OPENABLE)
      .setType("*/*")
      .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
    runOnUiThread { startActivityForResult(intent, 1) }
  }

  @Deprecated("Deprecated in Java")
  override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
    val clip = data?.clipData
    val uris = when {
      resultCode != RESULT_OK || data == null -> emptyList()
      clip != null -> List(clip.itemCount) { clip.getItemAt(it).uri }
      else -> listOfNotNull(data.data)
    }
    report(uris, false)
  }

  /** Asks for names and sizes, which can be slow for files in the cloud. */
  private fun report(uris: List<Uri>, shared: Boolean) {
    thread {
      val files = uris.map(::describe)
      onFiles(
        uris.map(Uri::toString).toTypedArray(),
        files.map { it.first }.toTypedArray(),
        files.map { it.second }.toLongArray(),
        shared,
      )
    }
  }

  private fun describe(uri: Uri): Pair<String, Long> {
    var name = uri.lastPathSegment ?: "file"
    var size = -1L
    val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
    try {
      contentResolver.query(uri, columns, null, null, null)?.use {
        if (it.moveToFirst()) {
          name = it.getString(0) ?: name
          if (!it.isNull(1)) size = it.getLong(1)
        }
      }
      if (size < 0) contentResolver.openFileDescriptor(uri, "r")?.use { size = it.statSize }
    } catch (_: Exception) {
      // Another app answers here, and it may fail in any way. The size stays unknown, which the user is told.
    }
    return name to size
  }

  fun openFile(uri: String): Int =
    contentResolver.openFileDescriptor(Uri.parse(uri), "r")!!.detachFd()

  fun askText(tag: String, title: String, value: String) {
    runOnUiThread { showTextDialog(tag, title, value) }
  }

  private fun showTextDialog(tag: String, title: String, value: String) {
    val builder = AlertDialog.Builder(this, R.style.TextDialog)
    val input = EditText(builder.context).apply {
      inputType = InputType.TYPE_CLASS_TEXT or if (tag == "message") {
        InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES or
          InputType.TYPE_TEXT_FLAG_AUTO_CORRECT
      } else {
        InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
      }
      if (tag == "message") maxLines = 8
      setText(value)
      setSelection(value.length)
    }
    val space = (20 * resources.displayMetrics.density).toInt()
    val frame = FrameLayout(this).apply {
      setPadding(space, 0, space, 0)
      addView(input)
    }
    val dialog = builder
      .setTitle(title)
      .setView(frame)
      .setPositiveButton(android.R.string.ok) { _, _ -> onText(tag, input.text.toString()) }
      .setNegativeButton(android.R.string.cancel, null)
      .create()
    dialog.window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE)
    dialog.show()
    input.requestFocus()
  }

  companion object {
    /** The number of all notifications about transfers. Their ids tell them apart. */
    const val NEWS = 2

    init {
      System.loadLibrary("oxidesend_app")
    }

    @JvmStatic external fun onAnswer(id: String, accept: Boolean)
  }
}
