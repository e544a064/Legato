package io.github.e544a064.legato

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.view.inputmethod.InputMethodManager
import org.json.JSONArray
import org.json.JSONObject
import java.lang.ref.WeakReference

object LegatoBridge {
	const val PICK_TREE_REQUEST = 4101

	init {
		System.loadLibrary("legato_android")
		nativeInit()
	}

	private val mainHandler = Handler(Looper.getMainLooper())
	@Volatile
	private var activityRef: WeakReference<MainActivity>? = null
	@Volatile
	private var appContext: Context? = null

	@JvmStatic
	external fun nativeInit()
	@JvmStatic
	external fun nativePlaybackSnapshot(): String
	@JvmStatic
	external fun nativeMediaCommand(command: String, value: Long)
	@JvmStatic
	external fun nativeBackPressed()
	@JvmStatic
	external fun nativeActivityDestroyed()
	@JvmStatic
	external fun nativeSafTreePicked(uri: String)

	fun attachActivity(activity: MainActivity) {
		activityRef = WeakReference(activity)
		appContext = activity.applicationContext
	}

	fun detachActivity(activity: MainActivity) {
		if (activityRef?.get() === activity) {
			activityRef = null
		}
	}

	@JvmStatic
	fun context(): Context? = appContext ?: activityRef?.get()?.applicationContext

	@JvmStatic
	fun requestSafFolderPicker() {
		mainHandler.post {
			val activity = activityRef?.get() ?: return@post
			val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
				addFlags(
					Intent.FLAG_GRANT_READ_URI_PERMISSION
					or Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
					or Intent.FLAG_GRANT_PREFIX_URI_PERMISSION
				)
			}
			activity.startActivityForResult(intent, PICK_TREE_REQUEST)
		}
	}

	fun takeTreePermission(uri: Uri): Boolean {
		val context = context() ?: return false
		return try {
			context.contentResolver.takePersistableUriPermission(
				uri,
				Intent.FLAG_GRANT_READ_URI_PERMISSION
			)
			true
		} catch (_: Exception) {
			false
		}
	}

	fun releaseTree(treeUri: String) {
		val context = context() ?: return
		try {
			context.contentResolver.releasePersistableUriPermission(
				Uri.parse(treeUri),
				Intent.FLAG_GRANT_READ_URI_PERMISSION
			)
		} catch (_: Exception) {
		}
	}

	@JvmStatic
	fun finishActivity() {
		mainHandler.post {
			activityRef?.get()?.moveTaskToBack(true)
		}
	}

	@JvmStatic
	fun safeInsets(): String {
		val activity = activityRef?.get() ?: return "0,0,0,0"
		return try {
			val view = activity.window?.decorView ?: return "0,0,0,0"
			val insets = view.rootWindowInsets ?: return "0,0,0,0"
			if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
				val bars = insets.getInsets(
					android.view.WindowInsets.Type.systemBars()
					or android.view.WindowInsets.Type.displayCutout()
					or android.view.WindowInsets.Type.ime()
				)
				"${bars.left},${bars.top},${bars.right},${bars.bottom}"
			} else {
				@Suppress("DEPRECATION")
				"${insets.systemWindowInsetLeft},${insets.systemWindowInsetTop}," +
					"${insets.systemWindowInsetRight},${insets.systemWindowInsetBottom}"
			}
		} catch (_: Exception) {
			"0,0,0,0"
		}
	}

	@JvmStatic
	fun showKeyboard(visible: Boolean) {
		mainHandler.post {
			val activity = activityRef?.get() ?: return@post
			val view = activity.window?.decorView ?: return@post
			val manager = activity.getSystemService(Context.INPUT_METHOD_SERVICE)
				as? InputMethodManager ?: return@post
			if (visible) {
				view.requestFocus()
				manager.showSoftInput(view, InputMethodManager.SHOW_IMPLICIT)
			} else {
				manager.hideSoftInputFromWindow(view.windowToken, 0)
			}
		}
	}

	@JvmStatic
	fun onPlaybackUpdate(playing: Boolean) {
		mainHandler.post {
			val service = PlaybackService.instance
			if (service != null) {
				service.refreshNow()
				return@post
			}
			if (!playing) {
				return@post
			}
			val context = context() ?: return@post
			val intent = Intent(context, PlaybackService::class.java)
			.setAction(PlaybackService.ACTION_REFRESH)
			if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
				context.startForegroundService(intent)
			} else {
				context.startService(intent)
			}
		}
	}

	@JvmStatic
	fun listDocuments(treeUri: String, parentDocumentId: String): String {
		val context = context() ?: return errorJson("Legato is not ready")
		return try {
			val tree = Uri.parse(treeUri)
			val childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(
				tree,
				parentDocumentId
			)
			val projection = arrayOf(
				DocumentsContract.Document.COLUMN_DOCUMENT_ID,
				DocumentsContract.Document.COLUMN_DISPLAY_NAME,
				DocumentsContract.Document.COLUMN_MIME_TYPE,
				DocumentsContract.Document.COLUMN_SIZE,
				DocumentsContract.Document.COLUMN_LAST_MODIFIED
			)
			val result = JSONArray()
			context.contentResolver.query(childrenUri, projection, null, null, null)?.use { cursor ->
				val idIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DOCUMENT_ID)
				val nameIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
				val mimeIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_MIME_TYPE)
				val sizeIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_SIZE)
				val modifiedIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
				while (cursor.moveToNext()) {
					val documentId = if (idIndex >= 0) cursor.getString(idIndex) else null
					if (documentId.isNullOrEmpty()) {
						continue
					}
					val name = if (nameIndex >= 0) cursor.getString(nameIndex) else null
					val mime = if (mimeIndex >= 0) cursor.getString(mimeIndex) else null
					val documentUri = DocumentsContract.buildDocumentUriUsingTree(tree, documentId)
					val item = JSONObject()
					item.put("name", name ?: documentId.substringAfterLast('/'))
					item.put("document_id", documentId)
					item.put("uri", documentUri.toString())
					item.put("is_dir", mime == DocumentsContract.Document.MIME_TYPE_DIR)
					item.put("size", if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) cursor.getLong(sizeIndex) else 0L)
					if (modifiedIndex >= 0 && !cursor.isNull(modifiedIndex)) {
						item.put("modified_ms", cursor.getLong(modifiedIndex))
					} else {
						item.put("modified_ms", JSONObject.NULL)
					}
					result.put(item)
				}
			}
			result.toString()
		} catch (error: Exception) {
			errorJson(error.message ?: "Could not list document folder")
		}
	}

	@JvmStatic
	fun rootInfo(treeUri: String): String {
		val context = context() ?: return errorJson("Legato is not ready")
		return try {
			val tree = Uri.parse(treeUri)
			val documentId = DocumentsContract.getTreeDocumentId(tree)
			val documentUri = DocumentsContract.buildDocumentUriUsingTree(tree, documentId)
			var name = documentId.substringAfterLast('/').substringAfterLast(':')
			var size = 0L
			var modified: Long? = null
			val projection = arrayOf(
				DocumentsContract.Document.COLUMN_DISPLAY_NAME,
				DocumentsContract.Document.COLUMN_SIZE,
				DocumentsContract.Document.COLUMN_LAST_MODIFIED
			)
			context.contentResolver.query(documentUri, projection, null, null, null)?.use { cursor ->
				if (cursor.moveToFirst()) {
					val nameIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_DISPLAY_NAME)
					val sizeIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_SIZE)
					val modifiedIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
					if (nameIndex >= 0 && !cursor.isNull(nameIndex)) {
						val value = cursor.getString(nameIndex)
						if (!value.isNullOrEmpty()) {
							name = value
						}
					}
					if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
						size = cursor.getLong(sizeIndex)
					}
					if (modifiedIndex >= 0 && !cursor.isNull(modifiedIndex)) {
						modified = cursor.getLong(modifiedIndex)
					}
				}
			}
			val result = JSONObject()
			result.put("name", name)
			result.put("document_id", documentId)
			result.put("size", size)
			if (modified != null) {
				result.put("modified_ms", modified)
			} else {
				result.put("modified_ms", JSONObject.NULL)
			}
			result.toString()
		} catch (error: Exception) {
			errorJson(error.message ?: "Could not read the selected folder")
		}
	}

	@JvmStatic
	fun documentFingerprint(uri: String): String {
		val context = context() ?: return ""
		return try {
			val documentUri = Uri.parse(uri)
			val projection = arrayOf(
				DocumentsContract.Document.COLUMN_SIZE,
				DocumentsContract.Document.COLUMN_LAST_MODIFIED
			)
			var size = 0L
			var modified = 0L
			context.contentResolver.query(documentUri, projection, null, null, null)?.use { cursor ->
				if (cursor.moveToFirst()) {
					val sizeIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_SIZE)
					val modifiedIndex = cursor.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED)
					if (sizeIndex >= 0 && !cursor.isNull(sizeIndex)) {
						size = cursor.getLong(sizeIndex)
					}
					if (modifiedIndex >= 0 && !cursor.isNull(modifiedIndex)) {
						modified = cursor.getLong(modifiedIndex)
					}
				}
			}
			"$size:$modified"
		} catch (_: Exception) {
			""
		}
	}

	@JvmStatic
	fun openDocument(uri: String): Int {
		val context = context() ?: return -1
		return try {
			val descriptor = context.contentResolver.openFileDescriptor(
				Uri.parse(uri),
				"r"
			) ?: return -1
			val fd = descriptor.detachFd()
			descriptor.close()
			fd
		} catch (_: Exception) {
			-1
		}
	}

	@JvmStatic
	fun secretGet(key: String): String {
		val context = context() ?: return "0"
		return try {
			val value = SecretStore.get(context, key)
			if (value == null) "0" else "1$value"
		} catch (_: Exception) {
			"0"
		}
	}

	@JvmStatic
	fun secretSet(key: String, value: String): Boolean {
		val context = context() ?: return false
		return try {
			SecretStore.set(context, key, value)
			true
		} catch (_: Exception) {
			false
		}
	}

	@JvmStatic
	fun secretDelete(key: String): Boolean {
		val context = context() ?: return false
		return try {
			SecretStore.delete(context, key)
			true
		} catch (_: Exception) {
			false
		}
	}

	private fun errorJson(message: String): String {
		return JSONObject().put("error", message).toString()
	}
}
