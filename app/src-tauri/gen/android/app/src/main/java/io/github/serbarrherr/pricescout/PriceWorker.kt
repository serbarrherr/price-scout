package io.github.serbarrherr.pricescout

import android.annotation.SuppressLint
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.util.Log
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.TimeUnit
import org.json.JSONException
import org.json.JSONObject

/**
 * Asks the server for new notifications, even while the app is closed.
 *
 * Prices are checked every few hours, so polling is timely enough. It also
 * spares the battery and the permanent notification of an open connection.
 */
class PriceWorker(context: Context, parameters: WorkerParameters) : Worker(context, parameters) {
  private val notifications = NotificationManagerCompat.from(context)
  private val position = context.getSharedPreferences("notifications", Context.MODE_PRIVATE)

  override fun doWork(): Result {
    // Leave them on the server until they can be shown.
    if (!notifications.areNotificationsEnabled()) return Result.success()
    try {
      // Written by connection.rs.
      val file = File(applicationContext.applicationInfo.dataDir, "connection.json")
      if (file.exists()) check(JSONObject(file.readText()))
    } catch (error: IOException) {
      Log.w(TAG, "Server not available, trying again later", error)
    } catch (error: JSONException) {
      Log.w(TAG, "Unexpected answer from the server", error)
    }
    return Result.success()
  }

  private fun check(connection: JSONObject) {
    // Missing after logging out.
    val token = connection.optString("token").ifEmpty { return }
    val address = connection.getString("address")
    // The position only makes sense on the server it came from. Without one, the
    // server returns the current position and no notifications.
    val known = position.getString("address", null) == address
    val query = if (known) "?after=${position.getLong("last_id", 0)}" else ""

    val feed = download(URL("${address}api/notifications$query"), token)
    if (feed == null) {
      announceEndOfSession(token)
      return
    }
    val items = feed.getJSONArray("notifications")
    for (i in 0 until items.length()) show(items.getJSONObject(i))

    position.edit()
      .putString("address", address)
      .putLong("last_id", feed.getLong("last_id"))
      .apply()
  }

  /** Returns null if the session is over. */
  private fun download(url: URL, token: String): JSONObject? {
    val request = url.openConnection() as HttpURLConnection
    try {
      request.connectTimeout = TIMEOUT_MS
      request.readTimeout = TIMEOUT_MS
      request.instanceFollowRedirects = false
      request.setRequestProperty("Authorization", "Bearer $token")
      if (request.responseCode == HttpURLConnection.HTTP_UNAUTHORIZED) return null
      if (request.responseCode != HttpURLConnection.HTTP_OK) {
        throw IOException("The server answered ${request.responseCode}")
      }
      return JSONObject(request.inputStream.bufferedReader().use { it.readText() })
    } finally {
      request.disconnect()
    }
  }

  /** Otherwise the user would wait for prices that never come. Once is enough. */
  private fun announceEndOfSession(token: String) {
    if (position.getInt("ended_session", 0) == token.hashCode()) return
    val openApp = PendingIntent.getActivity(
      applicationContext,
      0,
      Intent(applicationContext, MainActivity::class.java),
      PendingIntent.FLAG_IMMUTABLE,
    )
    val title = applicationContext.getString(R.string.session_over)
    notify(0, title, applicationContext.getString(R.string.log_in_again), openApp)
    position.edit().putInt("ended_session", token.hashCode()).apply()
  }

  private fun show(item: JSONObject) {
    val id = item.getInt("id")
    val url = Uri.parse(item.getString("url"))
    // An intent can launch any app, so only let through what we expect.
    if (url.scheme != "https" || url.host?.removePrefix("www.") !in STORES) return
    val openStore = PendingIntent.getActivity(
      applicationContext,
      id,
      Intent(Intent.ACTION_VIEW, url),
      PendingIntent.FLAG_IMMUTABLE,
    )
    notify(id, item.getString("title"), item.getString("body"), openStore)
  }

  @SuppressLint("MissingPermission") // Checked in doWork.
  private fun notify(id: Int, title: String, body: String, onTap: PendingIntent) {
    notifications.createNotificationChannel(
      NotificationChannelCompat.Builder(CHANNEL, NotificationManagerCompat.IMPORTANCE_DEFAULT)
        .setName(applicationContext.getString(R.string.price_channel))
        .build(),
    )
    notifications.notify(
      id,
      NotificationCompat.Builder(applicationContext, CHANNEL)
        .setSmallIcon(R.drawable.ic_notification)
        .setContentTitle(title)
        .setContentText(body)
        .setStyle(NotificationCompat.BigTextStyle().bigText(body))
        .setContentIntent(onTap)
        .setAutoCancel(true)
        .build(),
    )
  }

  companion object {
    private const val TAG = "PriceWorker"
    private const val CHANNEL = "prices"
    private val STORES = setOf("amazon.es", "ldlc.com", "mediamarkt.es", "neobyte.es")
    private const val TIMEOUT_MS = 15_000
    /** The shortest interval Android allows. */
    private const val INTERVAL_MINUTES = 15L

    fun schedule(context: Context) {
      val work = PeriodicWorkRequestBuilder<PriceWorker>(INTERVAL_MINUTES, TimeUnit.MINUTES)
        .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
        .build()
      WorkManager.getInstance(context)
        .enqueueUniquePeriodicWork("prices", ExistingPeriodicWorkPolicy.KEEP, work)
    }
  }
}
