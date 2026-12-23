package io.github.e544a064.legato

import android.app.Application

class LegatoApplication : Application() {
	override fun onCreate() {
		super.onCreate()
		LegatoBridge.attachContext(this)
	}
}
