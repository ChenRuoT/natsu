package expo.modules.natsulink

import android.content.ContentResolver
import android.net.Uri
import android.provider.OpenableColumns
import android.util.Base64
import android.util.Base64OutputStream
import java.io.ByteArrayOutputStream
import java.io.IOException

// File.name is a URI basename. On Android a picked document URI often ends
// in an opaque provider ID. Use the grant from Files and ask for its label.
internal fun readPickedDocument(resolver: ContentResolver, rawUri: String, limit: Int): Map<String, String?> {
  val uri = Uri.parse(rawUri)
  require(uri.scheme == ContentResolver.SCHEME_CONTENT)
  require(limit in 0..10 * 1024 * 1024)
  val name = try {
    resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
      val index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
      if (index >= 0 && cursor.moveToFirst()) cursor.getString(index) else null
    }
  } catch (_: RuntimeException) {
    null // Some providers can stream a file but don't expose metadata.
  }
  val mime = try {
    resolver.getType(uri)
  } catch (_: RuntimeException) {
    null
  }
  val result = mapOf("name" to name, "mimeType" to mime)
  // Content providers may report an unknown or incorrect size. Read one
  // byte past the limit at most, without buffering a second raw file.
  val stream = resolver.openInputStream(uri) ?: throw IOException("Could not open document")
  val bytes = ByteArrayOutputStream()
  stream.use { input ->
    Base64OutputStream(bytes, Base64.NO_WRAP).use { output ->
      val buffer = ByteArray(32 * 1024)
      var remaining = limit
      while (true) {
        val count = input.read(buffer, 0, minOf(buffer.size, remaining + 1))
        if (count < 0) break
        if (count > remaining) return result + ("data" to null)
        if (count == 0) throw IOException("Could not read document")
        output.write(buffer, 0, count)
        remaining -= count
      }
    }
  }
  return result + ("data" to bytes.toString("US-ASCII"))
}
