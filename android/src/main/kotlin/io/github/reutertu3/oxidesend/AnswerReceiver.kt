package io.github.reutertu3.oxidesend

import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Takes Accept and Decline from a notification, without opening the app. */
class AnswerReceiver : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    val id = intent.data?.schemeSpecificPart ?: return
    // Also when the app has ended since, and there is nothing left to answer.
    context.getSystemService(NotificationManager::class.java).cancel(id, MainActivity.NEWS)
    MainActivity.onAnswer(id, intent.action == "accept")
  }
}
