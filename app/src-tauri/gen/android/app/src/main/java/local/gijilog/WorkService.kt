package local.gijilog

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.media.AudioManager
import android.media.AudioRecordingConfiguration
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/** 画面を消しても続ける仕事。Rust（phone.rs）の Work と同じ */
enum class Work(val title: String, val about: String) {
  NOTHING("", ""),
  RECORDING("録音しています", "押すと、録音の画面を開きます"),
  WRITING("文字にしています", "画面を閉じても続きます");

  companion object {
    fun of(name: String) = entries.first { it.name.equals(name, ignoreCase = true) }
  }
}

/**
 * 録音と文字起こしの間、画面を消しても止められないようにする常駐。
 *
 * 約束：
 *   - 動いている間は、必ず知らせを出す。仕事が済めば、自分で消える
 *   - 音にも記録にも触らない（録音は Rust の側が行う）
 *   - マイクをほかのアプリに取られて無音になったら、知らせの文を替え、画面にも伝える
 */
class WorkService : Service() {
  private var isSilenced = false
  private lateinit var awake: PowerManager.WakeLock
  private val audio by lazy { getSystemService(AudioManager::class.java) }
  private val silenceWatcher = object : AudioManager.AudioRecordingCallback() {
    override fun onRecordingConfigChanged(configs: List<AudioRecordingConfiguration>) {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        // 届くのは、自分のアプリの録音だけ
        showSilence(configs.any { it.isClientSilenced })
      }
    }
  }

  override fun onCreate() {
    super.onCreate()
    val channel = NotificationChannel(CHANNEL, "録音と文字起こし", NotificationManager.IMPORTANCE_LOW)
    getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "gijilog:work")
    awake.setReferenceCounted(false)
    audio.registerAudioRecordingCallback(silenceWatcher, null)
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    work = Work.of(intent?.getStringExtra(WORK) ?: Work.NOTHING.name)
    if (work != Work.RECORDING) {
      isSilenced = false
    }
    try {
      begin()
    } catch (error: Exception) {
      // 許しが無いなどで常駐できなくても、アプリは落とさない。画面を開いている間は続く
      Log.w(TAG, "常駐を始められません", error)
      stopSelf()
      return START_NOT_STICKY
    }
    if (work == Work.NOTHING) {
      finish()
    } else {
      awake.acquire(LONGEST_WORK_MS)
    }
    return START_NOT_STICKY
  }

  /** Android が決めた時間の上限（文字にする仕事は、1日6時間まで）に来た。続きは、アプリを開いた時に進む */
  override fun onTimeout(startId: Int, fgsType: Int) = finish()

  override fun onDestroy() {
    work = Work.NOTHING
    audio.unregisterAudioRecordingCallback(silenceWatcher)
    awake.release()
    super.onDestroy()
  }

  override fun onBind(intent: Intent?): IBinder? = null

  /** ServiceCompat は、知らない種類（MEDIA_PROCESSING）を消してしまうので使わない */
  private fun begin() {
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
      startForeground(NOTICE_ID, notice(), kindOf(work))
    } else {
      startForeground(NOTICE_ID, notice())
    }
  }

  private fun finish() {
    ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
    stopSelf()
  }

  private fun showSilence(isNowSilenced: Boolean) {
    if (work != Work.RECORDING || isNowSilenced == isSilenced) {
      return
    }
    isSilenced = isNowSilenced
    getSystemService(NotificationManager::class.java).notify(NOTICE_ID, notice())
    onSilenceChanged?.invoke(isNowSilenced)
  }

  private fun notice(): Notification {
    val title = if (isSilenced) "音が入っていません" else work.title
    val about = if (isSilenced) "通話やほかのアプリが、マイクを使っています" else work.about
    return builder(this, CHANNEL, title, about)
      .setOngoing(true)
      .setSilent(true)
      .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
      .build()
  }

  companion object {
    private const val TAG = "Gijilog"
    private const val CHANNEL = "work"
    private const val STOPPED_CHANNEL = "stopped"
    private const val NOTICE_ID = 1
    private const val STOPPED_ID = 2
    private const val WORK = "work"
    /** 止め忘れても、いつかは眠れるようにする上限 */
    private const val LONGEST_WORK_MS = 12 * 60 * 60 * 1000L

    /** 今、常駐して続けている仕事 */
    @Volatile
    private var work = Work.NOTHING

    /** 音が入らなくなった時と、戻った時に呼ぶ */
    @Volatile
    var onSilenceChanged: ((Boolean) -> Unit)? = null

    /** 仕事に合わせて、常駐を始める・替える・やめる。始められるのは、アプリが前に出ている時だけ */
    fun show(context: Context, work: Work) {
      val intent = Intent(context, WorkService::class.java)
      if (work == Work.NOTHING) {
        context.stopService(intent)
      } else {
        ContextCompat.startForegroundService(context, intent.putExtra(WORK, work.name))
      }
    }

    /** 録音中に画面が無くなる時に呼ぶ。気づかないまま録音が止まるのを防ぐ */
    fun tellIfRecordingEnds(context: Context) {
      if (work != Work.RECORDING) {
        return
      }
      val notices = context.getSystemService(NotificationManager::class.java)
      notices.createNotificationChannel(
        NotificationChannel(STOPPED_CHANNEL, "録音が止まった知らせ", NotificationManager.IMPORTANCE_HIGH),
      )
      val notice = builder(context, STOPPED_CHANNEL, "録音は止まりました", "アプリが閉じられました。ここまでの録音は残っています。押すと開きます")
      notices.notify(STOPPED_ID, notice.setAutoCancel(true).build())
    }

    /** 押すとアプリが開く知らせ */
    private fun builder(context: Context, channel: String, title: String, about: String): NotificationCompat.Builder {
      val open = PendingIntent.getActivity(
        context, 0,
        Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_IMMUTABLE,
      )
      return NotificationCompat.Builder(context, channel)
        .setSmallIcon(R.drawable.ic_notice)
        .setContentTitle(title)
        .setContentText(about)
        .setContentIntent(open)
    }

    private fun kindOf(work: Work): Int = when {
      work == Work.RECORDING && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R ->
        ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
      Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM ->
        ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING
      else -> ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
    }
  }
}
