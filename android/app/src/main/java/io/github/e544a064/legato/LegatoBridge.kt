package io.github.e544a064.legato

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.Color
import android.graphics.Typeface
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.DocumentsContract
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.EditText
import android.widget.FrameLayout
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.window.BackEvent
import android.window.OnBackAnimationCallback
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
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
	private var textField: EditText? = null
	private var textFieldKey: String? = null
	private var suppressTextEvents = false
	private var reportedText: String? = null
	private var reportedSelectionStart = -1
	private var reportedSelectionEnd = -1
	private var activeTextKey: String? = null
	private var activeTextActivation = -1L
	private var backCallback: OnBackInvokedCallback? = null
	private var backCallbackRegistered = false
	private var backCallbackEnabled = false
	private val selectionPoll = object : Runnable {
		override fun run() {
			val edit = textField
			val key = textFieldKey
			if (edit != null && key != null && edit.visibility == android.view.View.VISIBLE) {
				reportText(edit)
			}
			mainHandler.postDelayed(this, 100L)
		}
	}

	private fun reportText(edit: EditText) {
		if (suppressTextEvents) {
			return
		}
		val key = textFieldKey ?: return
		val text = edit.text.toString()
		val start = edit.selectionStart
		val end = edit.selectionEnd
		if (start < 0 || end < 0) {
			return
		}
		if (
			text == reportedText
			&& start == reportedSelectionStart
			&& end == reportedSelectionEnd
		) {
			return
		}
		reportedText = text
		reportedSelectionStart = start
		reportedSelectionEnd = end
		nativeTextChanged(key, text, start, end)
	}

	@JvmStatic
	external fun nativeInit()
	@JvmStatic
	external fun nativePlaybackSnapshot(): String
	@JvmStatic
	external fun nativeMediaCommand(command: String, value: Long)
	@JvmStatic
	external fun nativeBackPressed()
	@JvmStatic
	external fun nativeBackStarted(progress: Float, touchX: Float, swipeEdge: Int)
	@JvmStatic
	external fun nativeBackProgressed(progress: Float)
	@JvmStatic
	external fun nativeBackCancelled()
	@JvmStatic
	external fun nativeBackInvoked()
	@JvmStatic
	external fun nativeActivityDestroyed()
	@JvmStatic
	external fun nativeSafTreePicked(uri: String)
	@JvmStatic
	external fun nativeTextChanged(key: String, text: String, selectionStart: Int, selectionEnd: Int)
	@JvmStatic
	external fun nativeTextSubmit(key: String)

	@JvmStatic
	fun debugLog(message: String) {
		Log.d("Legato", message)
	}

	@JvmStatic
	fun readClipboard(): String {
		val context = context() ?: return ""
		val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return ""
		val clip = manager.primaryClip ?: return ""
		if (clip.itemCount == 0) {
			return ""
		}
		return clip.getItemAt(0).coerceToText(context)?.toString() ?: ""
	}

	@JvmStatic
	fun writeClipboard(text: String) {
		val context = context() ?: return
		val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
		manager.setPrimaryClip(ClipData.newPlainText("Legato", text))
	}

	fun attachActivity(activity: MainActivity) {
		activityRef = WeakReference(activity)
		appContext = activity.applicationContext
	}

	@JvmStatic
	fun attachContext(context: Context) {
		appContext = context.applicationContext
	}

	@JvmStatic
	fun setBackCallbackEnabled(enabled: Boolean) {
		mainHandler.post {
			backCallbackEnabled = enabled
			updateBackCallback()
		}
	}

	private fun updateBackCallback() {
		if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
			return
		}
		val activity = activityRef?.get() ?: return
		val dispatcher = activity.onBackInvokedDispatcher
		if (backCallbackEnabled) {
			if (backCallback == null) {
				backCallback = createBackCallback()
			}
			if (!backCallbackRegistered) {
				dispatcher.registerOnBackInvokedCallback(
					OnBackInvokedDispatcher.PRIORITY_DEFAULT,
					backCallback!!
				)
				backCallbackRegistered = true
			}
		} else if (backCallbackRegistered) {
			backCallback?.let { dispatcher.unregisterOnBackInvokedCallback(it) }
			backCallbackRegistered = false
		}
	}

	private fun createBackCallback(): OnBackInvokedCallback {
		if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
			return object : OnBackAnimationCallback {
				override fun onBackStarted(backEvent: BackEvent) {
					nativeBackStarted(
						backEvent.progress,
						backEvent.touchX,
						backEvent.swipeEdge
					)
				}

				override fun onBackProgressed(backEvent: BackEvent) {
					nativeBackProgressed(backEvent.progress)
				}

				override fun onBackCancelled() {
					nativeBackCancelled()
				}

				override fun onBackInvoked() {
					nativeBackInvoked()
				}
			}
		}
		return object : OnBackInvokedCallback {
			override fun onBackInvoked() {
				nativeBackInvoked()
			}
		}
	}

	fun detachActivity(activity: MainActivity) {
		if (activityRef?.get() === activity) {
			if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && backCallbackRegistered) {
				try {
					val dispatcher = activity.onBackInvokedDispatcher
					dispatcher.unregisterOnBackInvokedCallback(backCallback!!)
				} catch (_: Exception) {
				}
			}
			backCallbackRegistered = false
			backCallback = null
			backCallbackEnabled = false
			activityRef = null
			textField = null
			resetTextState()
		}
	}

	private fun resetTextState() {
		mainHandler.removeCallbacks(selectionPoll)
		textFieldKey = null
		reportedText = null
		reportedSelectionStart = -1
		reportedSelectionEnd = -1
		activeTextKey = null
		activeTextActivation = -1L
		suppressTextEvents = false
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

	@JvmStatic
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
	fun setKeepScreenOn(enabled: Boolean) {
		mainHandler.post {
			val window = activityRef?.get()?.window ?: return@post
			if (enabled) {
				window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
			} else {
				window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
			}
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
					WindowInsets.Type.systemBars()
					or WindowInsets.Type.displayCutout()
					or WindowInsets.Type.ime()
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
	fun setTextFieldInfo(json: String) {
		mainHandler.post {
			val activity = activityRef?.get() ?: return@post
			val info = try {
				JSONObject(json)
			} catch (_: Exception) {
				return@post
			}
			if (!info.optBoolean("active", false)) {
				Log.d("Legato", "text field inactive")
				clearTextField()
				return@post
			}
			val edit = ensureTextField(activity)
			val key = info.optString("key")
			if (key.isNullOrEmpty()) {
				clearTextField()
				return@post
			}
			val density = activity.resources.displayMetrics.density.coerceAtLeast(0.25f)
			val params = edit.layoutParams as? FrameLayout.LayoutParams ?: return@post
			params.leftMargin = (info.optDouble("x", 0.0) * density).toInt()
			params.topMargin = (info.optDouble("y", 0.0) * density).toInt()
			params.width = (info.optDouble("width", 0.0) * density).toInt().coerceAtLeast(1)
			params.height = (info.optDouble("height", 0.0) * density).toInt().coerceAtLeast(1)
			edit.layoutParams = params

			val secret = info.optBoolean("secret", false)
			val url = info.optBoolean("url", false)
			val inputType = if (secret) {
				InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
			} else if (url) {
				InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
			} else {
				InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_NORMAL
			}
			val text = info.optString("text")
			suppressTextEvents = true
			textFieldKey = key
			if (edit.inputType != inputType) {
				edit.inputType = inputType
			}
			if (edit.imeOptions != EditorInfo.IME_ACTION_DONE) {
				edit.imeOptions = EditorInfo.IME_ACTION_DONE
			}
			edit.hint = info.optString("placeholder")
			if (edit.text.toString() != text) {
				edit.setText(text)
			}
			val start = info.optInt("selection_start", text.length).coerceIn(0, text.length)
			val end = info.optInt("selection_end", start).coerceIn(start, text.length)
			if (edit.selectionStart != start || edit.selectionEnd != end) {
				edit.setSelection(start, end)
			}
			reportedText = text
			reportedSelectionStart = start
			reportedSelectionEnd = end
			suppressTextEvents = false
			mainHandler.removeCallbacks(selectionPoll)
			mainHandler.post(selectionPoll)
			edit.visibility = android.view.View.VISIBLE
			edit.bringToFront()
			val activation = info.optLong("activation", -1L)
			if (key != activeTextKey || activation != activeTextActivation) {
				activeTextKey = key
				activeTextActivation = activation
				edit.requestFocus()
				val manager = activity.getSystemService(Context.INPUT_METHOD_SERVICE)
					as? InputMethodManager
				manager?.showSoftInput(edit, 0)
				Log.d("Legato", "text field activate key=$key")
			}
		}
	}

	@JvmStatic
	fun clearTextField() {
		mainHandler.post {
			Log.d("Legato", "clear text field")
			val edit = textField ?: return@post
			suppressTextEvents = true
			val manager = context()?.getSystemService(Context.INPUT_METHOD_SERVICE)
				as? InputMethodManager
			manager?.hideSoftInputFromWindow(edit.windowToken, 0)
			edit.clearFocus()
			edit.visibility = android.view.View.GONE
			resetTextState()
		}
	}

	private fun ensureTextField(activity: MainActivity): EditText {
		textField?.let { existing ->
			if (existing.parent != null) {
				return existing
			}
		}
		val root = activity.window?.decorView as? ViewGroup ?: throw IllegalStateException("No decor view")
		val density = activity.resources.displayMetrics.density.coerceAtLeast(0.25f)
		val textInset = (12.0 * density).toInt()
		val edit = object : EditText(activity) {
			override fun onSelectionChanged(selStart: Int, selEnd: Int) {
				super.onSelectionChanged(selStart, selEnd)
				if (textField === this) {
					reportText(this)
				}
			}
		}
		edit.apply {
			setBackgroundColor(Color.TRANSPARENT)
			setTextColor(Color.TRANSPARENT)
			setHintTextColor(Color.TRANSPARENT)
			highlightColor = Color.TRANSPARENT
			isCursorVisible = false
			setHint("")
			setPadding(textInset, 0, textInset, 0)
			gravity = Gravity.CENTER_VERTICAL or Gravity.START
			includeFontPadding = false
			setTypeface(Typeface.createFromAsset(activity.assets, "fonts/Inter-Regular.ttf"))
			setTextSize(TypedValue.COMPLEX_UNIT_PX, 14.0f * density)
			isFocusable = true
			isFocusableInTouchMode = true
			setSingleLine(true)
			imeOptions = EditorInfo.IME_ACTION_DONE
			visibility = android.view.View.GONE
			addTextChangedListener(object : TextWatcher {
				override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) = Unit
				override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) = Unit
				override fun afterTextChanged(s: Editable?) {
					reportText(edit)
				}
			})
			setOnEditorActionListener { _, _, _ ->
				textFieldKey?.let { nativeTextSubmit(it) }
				true
			}
		}
		root.addView(
			edit,
			FrameLayout.LayoutParams(
				FrameLayout.LayoutParams.WRAP_CONTENT,
				FrameLayout.LayoutParams.WRAP_CONTENT
			)
		)
		textField = edit
		return edit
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
		val context = context() ?: return "2context unavailable"
		return try {
			val value = SecretStore.get(context, key)
			if (value == null) "0" else "1$value"
		} catch (error: Exception) {
			val detail = error.message?.takeIf { it.isNotBlank() } ?: error.javaClass.simpleName
			"2$detail"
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
