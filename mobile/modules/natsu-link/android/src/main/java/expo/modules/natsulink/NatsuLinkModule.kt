package expo.modules.natsulink

import android.Manifest
import android.os.Build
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
