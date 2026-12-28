package local.gijilog

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.OpenableColumns
import androidx.activity.result.ActivityResult
import androidx.core.content.FileProvider
import app.tauri.PermissionState
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.Permission
import app.tauri.annotation.PermissionCallback
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Channel
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import kotlin.concurrent.thread

@InvokeArg
class KeepRunningArgs {
  lateinit var work: String
}

@InvokeArg
class WatchMicArgs {
  lateinit var onChange: Channel
}

@InvokeArg
class PickAudioArgs {
  lateinit var extensions: Array<String>
}

@InvokeArg
class FolderArgs {
  lateinit var folder: String
}

private const val MIC = "mic"
private const val NOTICE = "notice"

/**
 * Rust（phone.rs）からの頼みごとを、Android の仕組みで行う。
 *
 * 約束：
 *   - 大きなファイルの写しは、画面とは別のスレッドで行う
 *   - 外へ渡すのは、頼まれた1つのフォルダの中のファイルだけ
 *   - 返事は、頼みごと1つにつき、必ず1回返す
 */
@TauriPlugin(
  permissions = [
    Permission(strings = [Manifest.permission.RECORD_AUDIO], alias = MIC),
    Permission(strings = [Manifest.permission.POST_NOTIFICATIONS], alias = NOTICE),
  ],
)
class PhonePlugin(private val activity: Activity) : Plugin(activity) {
  // ---- マイクの許可と、常駐 ----

  /** 知らせの許可も一緒に聞く。知らせの方は、断られても録音できる */
  @Command
  fun askMic(invoke: Invoke) {
    if (hasMic()) {
      answerMic(invoke)
      return
    }
    val wanted = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) arrayOf(MIC, NOTICE) else arrayOf(MIC)
    requestPermissionForAliases(wanted, invoke, "micAnswered")
  }

  @PermissionCallback
  fun micAnswered(invoke: Invoke) = answerMic(invoke)

  private fun hasMic() = getPermissionState(MIC) == PermissionState.GRANTED

  private fun answerMic(invoke: Invoke) = invoke.resolve(JSObject().apply { put("granted", hasMic()) })

  @Command
  fun keepRunning(invoke: Invoke) = answering(invoke) {
    WorkService.show(activity, Work.of(invoke.parseArgs(KeepRunningArgs::class.java).work))
    invoke.resolve()
  }

  @Command
  fun watchMic(invoke: Invoke) = answering(invoke) {
    val onChange = invoke.parseArgs(WatchMicArgs::class.java).onChange
    WorkService.onSilenceChanged = { isSilenced ->
      onChange.send(JSObject().apply { put("silenced", isSilenced) })
    }
    invoke.resolve()
  }

  // ---- 音声ファイルの取り込み ----

  @Command
  fun pickAudio(invoke: Invoke) = answering(invoke) {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
      addCategory(Intent.CATEGORY_OPENABLE)
      // 録音アプリによって種類の名前が違うので、音声と、音声だけの mp4 を広く見せる
      type = "*/*"
      putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("audio/*", "video/mp4", "application/ogg"))
    }
    startActivityForResult(invoke, intent, "audioPicked")
  }

  /** 選ばれたファイルを、元の名前のまま、アプリの中の一時置き場へ写す */
  @ActivityCallback
  fun audioPicked(invoke: Invoke, result: ActivityResult) = answering(invoke) {
    val source = result.data?.data
    if (result.resultCode != Activity.RESULT_OK || source == null) {
      invoke.resolve(JSObject().apply { put("path", null) })
      return@answering
    }
    val extensions = invoke.parseArgs(PickAudioArgs::class.java).extensions
    inBackground(invoke) {
      val folder = File(activity.cacheDir, "import")
      // 前に途中で落ちた時の残りを片づける
      folder.deleteRecursively()
      folder.mkdirs()
      val copy = File(folder, fileNameFor(source, extensions))
      open(source).use { input -> copy.outputStream().use { input.copyTo(it) } }
      invoke.resolve(JSObject().apply { put("path", copy.absolutePath) })
    }
  }

  /** ファイルの名前。拡張子が無いか違う時は、種類から補う（中身は、Rust の側が確かめる） */
  private fun fileNameFor(source: Uri, extensions: Array<String>): String {
    val shown = activity.contentResolver
      .query(source, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
      ?.use { if (it.moveToFirst()) it.getString(0) else null }
    val name = (shown ?: "音声").replace(Regex("[/\\\\\\u0000-\\u001f]"), "_").trim().trimStart('.')
    val safe = name.ifEmpty { "音声" }.takeLast(LONGEST_NAME)
    if (extensions.any { safe.endsWith(".$it", ignoreCase = true) }) {
      return safe
    }
    val byKind = when (activity.contentResolver.getType(source)) {
      "audio/mpeg", "audio/mp3" -> "mp3"
      "audio/wav", "audio/x-wav", "audio/vnd.wave" -> "wav"
      "audio/mp4", "audio/m4a", "audio/x-m4a", "video/mp4" -> "m4a"
      else -> return safe
    }
    return "$safe.$byKind"
  }

  private fun open(source: Uri) =
    activity.contentResolver.openInputStream(source) ?: throw IllegalStateException("ファイルを開けません")

  // ---- 書き出した物を渡す ----

  @Command
  fun share(invoke: Invoke) = answering(invoke) {
    val files = filesIn(invoke)
    val uris = ArrayList(files.map { FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", it) })
    val intent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
      type = "*/*"
      putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris)
      // 選んだアプリにだけ、この2ファイルを読む許しを渡す
      clipData = ClipData.newRawUri(null, uris.first()).apply {
        uris.drop(1).forEach { addItem(ClipData.Item(it)) }
      }
      addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    }
    activity.startActivity(Intent.createChooser(intent, null))
    invoke.resolve()
  }

  @Command
  fun saveCopy(invoke: Invoke) = answering(invoke) {
    filesIn(invoke)
    startActivityForResult(invoke, Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), "copyPlacePicked")
  }

  @ActivityCallback
  fun copyPlacePicked(invoke: Invoke, result: ActivityResult) = answering(invoke) {
    val tree = result.data?.data
    if (result.resultCode != Activity.RESULT_OK || tree == null) {
      invoke.resolve(JSObject().apply { put("saved", false) })
      return@answering
    }
    val files = filesIn(invoke)
    inBackground(invoke) {
      val resolver = activity.contentResolver
      val top = DocumentsContract.buildDocumentUriUsingTree(tree, DocumentsContract.getTreeDocumentId(tree))
      val folderName = files.first().parentFile!!.name
      val folder = DocumentsContract.createDocument(resolver, top, DocumentsContract.Document.MIME_TYPE_DIR, folderName)
        ?: throw IllegalStateException("フォルダを作れません")
      for (file in files) {
        // 種類を決めつけると、名前の後ろに別の拡張子を足されることがある
        val copy = DocumentsContract.createDocument(resolver, folder, "application/octet-stream", file.name)
          ?: throw IllegalStateException("ファイルを作れません")
        val output = resolver.openOutputStream(copy) ?: throw IllegalStateException("ファイルに書けません")
        output.use { to -> file.inputStream().use { it.copyTo(to) } }
      }
      invoke.resolve(JSObject().apply { put("saved", true) })
    }
  }

  private fun filesIn(invoke: Invoke): List<File> {
    val folder = File(invoke.parseArgs(FolderArgs::class.java).folder)
    val files = folder.listFiles { file -> file.isFile }?.sorted().orEmpty()
    check(files.isNotEmpty()) { "書き出したファイルがありません。先に、書き出してください" }
    return files
  }

  // ---- 返事 ----

  private fun answering(invoke: Invoke, action: () -> Unit) {
    try {
      action()
    } catch (error: Exception) {
      invoke.reject(error.message ?: error.javaClass.simpleName)
    }
  }

  private fun inBackground(invoke: Invoke, action: () -> Unit) {
    thread { answering(invoke, action) }
  }

  private companion object {
    /** 名前の長さの上限（文字）。長い名前の日本語でも、Android の上限（255バイト）に収まる */
    const val LONGEST_NAME = 70
  }
}
