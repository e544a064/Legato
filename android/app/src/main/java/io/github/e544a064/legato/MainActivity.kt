package io.github.e544a064.legato

import android.Manifest
import android.app.NativeActivity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle

class MainActivity : NativeActivity() {
	override fun onCreate(savedInstanceState: Bundle?) {
		LegatoBridge.attachContext(applicationContext)
		super.onCreate(savedInstanceState)
		LegatoBridge.attachActivity(this)
		if (
			Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
			&& checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
				!= PackageManager.PERMISSION_GRANTED
		) {
			requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 4102)
		}
	}

	override fun onDestroy() {
		LegatoBridge.nativeActivityDestroyed()
		LegatoBridge.detachActivity(this)
		super.onDestroy()
	}

	override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
		super.onActivityResult(requestCode, resultCode, data)
		if (requestCode == LegatoBridge.PICK_TREE_REQUEST && resultCode == RESULT_OK) {
			val uri = data?.data ?: return
			LegatoBridge.takeTreePermission(uri)
			LegatoBridge.nativeSafTreePicked(uri.toString())
		}
	}

	@Suppress("DEPRECATION")
	override fun onBackPressed() {
		LegatoBridge.nativeBackPressed()
	}
}
