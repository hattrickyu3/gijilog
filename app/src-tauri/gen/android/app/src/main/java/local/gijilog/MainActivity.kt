package local.gijilog

import android.os.Bundle
import android.webkit.WebView
import androidx.activity.OnBackPressedCallback
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.updatePadding

/** 画面を出す所。中身は、ほとんど Tauri が受け持つ */
class MainActivity : TauriActivity() {
  /** 「戻る」は、下で自分で受け持つ */
  override val handleBackNavigation = false

  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
    keepClearOfBars()
  }

  /**
   * 「戻る」：画面の中で戻れれば戻る。戻れなければ、アプリを閉じずに裏へ回す（録音は続く）。
   * 裏へ回した画面を Android に片づけられるので、録音中でも「最近使ったアプリ」の一覧からは外さない
   */
  override fun onWebViewCreate(webView: WebView) {
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        if (webView.canGoBack()) webView.goBack() else moveTaskToBack(true)
      }
    })
  }

  /** 一覧から払いのけられた時など。画面が無くなると、録音も止まる（Rust の側が、書き終えてから終わる） */
  override fun onDestroy() {
    WorkService.tellIfRecordingEnds(this)
    super.onDestroy()
  }

  /** 上の時計、下の操作の帯、文字を打つ板に、画面の中身が隠れないようにする */
  private fun keepClearOfBars() {
    ViewCompat.setOnApplyWindowInsetsListener(findViewById(android.R.id.content)) { view, insets ->
      val hidden = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout() or WindowInsetsCompat.Type.ime()
      )
      view.updatePadding(hidden.left, hidden.top, hidden.right, hidden.bottom)
      WindowInsetsCompat.CONSUMED
    }
  }
}
