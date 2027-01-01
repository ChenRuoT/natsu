package expo.modules.natsulink

import android.Manifest
import android.os.Build
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import expo.modules.kotlin.functions.Coroutine
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

class NatsuLinkModule : Module() {
  companion object { init { System.loadLibrary("natsu_mobile_link") } }
  private external fun nativeCall(input: String): String
  override fun definition() = ModuleDefinition {
    Name("NatsuLink")
    // One settled sample after an interrupted keyboard transition. Keep the
    // keyboard controller's animation/listeners and avoid reading field text.
    AsyncFunction("keyboardWindow") Coroutine { composerId: String ->
      withContext(Dispatchers.Main.immediate) {
        val window = appContext.currentActivity?.window ?: return@withContext null
        val root = window.decorView
        if (!root.isAttachedToWindow || !root.hasWindowFocus()) return@withContext null
        val insets = ViewCompat.getRootWindowInsets(root) ?: return@withContext null
        val ime = WindowInsetsCompat.Type.ime()
        val focus = window.currentFocus
        val density = root.resources.displayMetrics.density
        mapOf(
          "visible" to insets.isVisible(ime),
          "bottom" to insets.getInsets(ime).bottom / density,
          "width" to root.width / density,
          "height" to root.height / density,
          "target" to (focus?.id ?: -1),
          "composer" to (focus?.getTag(com.facebook.react.R.id.view_tag_native_id) == composerId),
        )
      }
    }
    AsyncFunction("shouldExplainNotificationPermission") {
      Build.VERSION.SDK_INT >= 33 &&
        appContext.currentActivity?.shouldShowRequestPermissionRationale(
          Manifest.permission.POST_NOTIFICATIONS
        ) == true
    }
    AsyncFunction("readPickedDocument") Coroutine { uri: String, limit: Int ->
      val resolver = requireNotNull(appContext.reactContext).contentResolver
      withContext(Dispatchers.IO) { readPickedDocument(resolver, uri, limit) }
    }
    AsyncFunction("execute") Coroutine { input: String ->
      // A synchronous JNI call can wait for a watch update for seconds. Keep
      // Expo's shared module queue free for pickers and other native actions.
      withContext(Dispatchers.IO) { nativeCall(input) }
    }
  }
}
