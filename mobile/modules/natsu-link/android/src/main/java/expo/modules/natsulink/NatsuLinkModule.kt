package expo.modules.natsulink

import android.Manifest
import android.os.Build
import android.os.Looper
import android.widget.EditText
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import com.facebook.react.bridge.ReactContext
import com.facebook.react.uimanager.UIManagerHelper
import com.facebook.react.uimanager.events.EventDispatcher
import com.facebook.react.uimanager.events.EventDispatcherListener
import com.facebook.react.uimanager.events.TouchEvent
import com.facebook.react.uimanager.events.TouchEventType
import expo.modules.kotlin.functions.Coroutine
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

class NatsuLinkModule : Module() {
  companion object { init { System.loadLibrary("natsu_mobile_link") } }
  private external fun nativeCall(input: String): String
  // TextView can clear the selection on release before JS gets onPressIn.
  // Record only the start timestamp of a touch that dismisses a selection.
  // No event interception, text, coordinates or composer selections.
  @Volatile private var selectedAt = Long.MIN_VALUE
  private var dispatcher: EventDispatcher? = null
  private val selection = EventDispatcherListener { event ->
    if (event is TouchEvent && event.getTouchEventType() == TouchEventType.START &&
      Looper.myLooper() == Looper.getMainLooper()) {
      val focus = appContext.currentActivity?.window?.currentFocus
      if (focus is TextView && focus !is EditText && focus.hasSelection()) {
        selectedAt = event.timestampMs
      }
    }
  }
  override fun definition() = ModuleDefinition {
    Name("NatsuLink")
    OnCreate {
      dispatcher = (appContext.reactContext as? ReactContext)?.let { UIManagerHelper.getEventDispatcher(it) }
      dispatcher?.addListener(selection)
    }
    OnDestroy {
      dispatcher?.removeListener(selection)
      dispatcher = null
    }
    Function("hasTextSelection") { timestamp: Double -> selectedAt == timestamp.toLong() }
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
