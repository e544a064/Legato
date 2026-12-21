package io.github.e544a064.legato

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import org.json.JSONObject

class PlaybackService : Service() {
	companion object {
		const val ACTION_REFRESH = "io.github.e544a064.legato.REFRESH"
		const val ACTION_PREVIOUS = "io.github.e544a064.legato.PREVIOUS"
		const val ACTION_TOGGLE = "io.github.e544a064.legato.TOGGLE"
		const val ACTION_NEXT = "io.github.e544a064.legato.NEXT"
		const val ACTION_STOP = "io.github.e544a064.legato.STOP"

		private const val CHANNEL_ID = "legato_playback"
		private const val NOTIFICATION_ID = 1001

		@Volatile
		var instance: PlaybackService? = null
	}

	private lateinit var mediaSession: MediaSession
	private lateinit var audioManager: AudioManager
	private lateinit var notificationManager: NotificationManager
	private var wakeLock: PowerManager.WakeLock? = null
	private val handler = Handler(Looper.getMainLooper())
	private var foregroundStarted = false
	private var currentPlaying = false
	private var focusRequested = false
	private var pauseForFocus = false
	private var resumeOnFocusGain = false
	private var audioFocusRequest: AudioFocusRequest? = null
	private var lastMetadataKey: String? = null
	private var lastNotificationKey: String? = null

	private val pollRunnable = object : Runnable {
		override fun run() {
			refreshNow()
			handler.postDelayed(this, 250L)
		}
	}

	private val noisyReceiver = object : BroadcastReceiver() {
		override fun onReceive(context: Context?, intent: Intent?) {
			if (intent?.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY) {
				resumeOnFocusGain = false
				if (currentPlaying) {
					LegatoBridge.nativeMediaCommand("pause", 0L)
				}
			}
		}
	}

	override fun onCreate() {
		super.onCreate()
		instance = this
		notificationManager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
		audioManager = getSystemService(Context.AUDIO_SERVICE) as AudioManager
		createChannel()
		mediaSession = MediaSession(this, "Legato")
		mediaSession.setCallback(object : MediaSession.Callback() {
			override fun onPlay() {
				LegatoBridge.nativeMediaCommand("play", 0L)
			}

			override fun onPause() {
				LegatoBridge.nativeMediaCommand("pause", 0L)
			}

			override fun onSkipToNext() {
				LegatoBridge.nativeMediaCommand("next", 0L)
			}

			override fun onSkipToPrevious() {
				LegatoBridge.nativeMediaCommand("previous", 0L)
			}

			override fun onSeekTo(pos: Long) {
				LegatoBridge.nativeMediaCommand("seek", pos)
			}

			override fun onStop() {
				LegatoBridge.nativeMediaCommand("stop", 0L)
				stopSelf()
			}
		})
		mediaSession.setFlags(
			MediaSession.FLAG_HANDLES_MEDIA_BUTTONS
			or MediaSession.FLAG_HANDLES_TRANSPORT_CONTROLS
		)
		mediaSession.isActive = true
		registerNoisyReceiver()
		handler.post(pollRunnable)
	}

	override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
		when (intent?.action) {
			ACTION_PREVIOUS -> LegatoBridge.nativeMediaCommand("previous", 0L)
			ACTION_TOGGLE -> {
				if (currentPlaying) {
					LegatoBridge.nativeMediaCommand("pause", 0L)
				} else {
					LegatoBridge.nativeMediaCommand("play", 0L)
				}
			}
			ACTION_NEXT -> LegatoBridge.nativeMediaCommand("next", 0L)
			ACTION_STOP -> {
				LegatoBridge.nativeMediaCommand("stop", 0L)
				stopSelf()
				return START_NOT_STICKY
			}
		}
		refreshNow()
		return START_NOT_STICKY
	}

	override fun onBind(intent: Intent?): IBinder? = null

	override fun onDestroy() {
		handler.removeCallbacksAndMessages(null)
		releaseWakeLock()
		abandonFocus()
		try {
			unregisterReceiver(noisyReceiver)
		} catch (_: Exception) {
		}
		mediaSession.isActive = false
		mediaSession.release()
		if (instance === this) {
			instance = null
		}
		super.onDestroy()
	}

	fun refreshNow() {
		val raw = try {
			LegatoBridge.nativePlaybackSnapshot()
		} catch (_: Throwable) {
			return
		}
		val snapshot = try {
			JSONObject(raw)
		} catch (_: Exception) {
			return
		}
		val status = snapshot.optString("status", "stopped")
		val playing = status == "playing"
		val title = snapshot.optString("title", "Nothing playing")
		val subtitle = snapshot.optString("subtitle", "")
		val nextTitle = snapshot.optString("next_title", "")
		val positionMs = snapshot.optLong("position_ms", 0L)
		val durationMs = snapshot.optLong("duration_ms", 0L)
		currentPlaying = playing

		val metadataKey = "$title\u0000$subtitle\u0000$durationMs"
		if (metadataKey != lastMetadataKey) {
			lastMetadataKey = metadataKey
			val metadata = MediaMetadata.Builder()
			.putString(MediaMetadata.METADATA_KEY_TITLE, title)
			.putString(MediaMetadata.METADATA_KEY_ARTIST, subtitle)
			.putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs)
			.build()
			mediaSession.setMetadata(metadata)
		}

		val state = when (status) {
			"playing" -> PlaybackState.STATE_PLAYING
			"paused" -> PlaybackState.STATE_PAUSED
			else -> PlaybackState.STATE_STOPPED
		}
		val actions = (
			PlaybackState.ACTION_PLAY
			or PlaybackState.ACTION_PAUSE
			or PlaybackState.ACTION_PLAY_PAUSE
			or PlaybackState.ACTION_SKIP_TO_NEXT
			or PlaybackState.ACTION_SKIP_TO_PREVIOUS
			or PlaybackState.ACTION_SEEK_TO
			or PlaybackState.ACTION_STOP
		)
		val playbackState = PlaybackState.Builder()
		.setActions(actions)
		.setState(state, positionMs, if (playing) 1.0f else 0.0f)
		.build()
		mediaSession.setPlaybackState(playbackState)

		updateAudioFocus(playing)
		updateWakeLock(playing)
		val notificationText = if (subtitle.isNotEmpty()) subtitle else nextTitle
		val notificationKey = "$title\u0000$notificationText\u0000$playing\u0000$durationMs"
		if (!foregroundStarted || notificationKey != lastNotificationKey) {
			lastNotificationKey = notificationKey
			val notification = buildNotification(
				title,
				notificationText,
				playing,
				durationMs
			)
			if (!foregroundStarted) {
				startForegroundNotification(notification)
				foregroundStarted = true
			} else {
				notificationManager.notify(NOTIFICATION_ID, notification)
			}
		}
	}

	private fun createChannel() {
		if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
			return
		}
		val channel = NotificationChannel(
			CHANNEL_ID,
			getString(R.string.playback_channel),
			NotificationManager.IMPORTANCE_LOW
		).apply {
			setShowBadge(false)
			lockscreenVisibility = Notification.VISIBILITY_PUBLIC
		}
		notificationManager.createNotificationChannel(channel)
	}

	private fun buildNotification(
		title: String,
		text: String,
		playing: Boolean,
		durationMs: Long
	): Notification {
		val flags = PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
		val contentIntent = PendingIntent.getActivity(
			this,
			0,
			Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
			flags
		)
		val previousIntent = actionIntent(ACTION_PREVIOUS, 1, flags)
		val toggleIntent = actionIntent(ACTION_TOGGLE, 2, flags)
		val nextIntent = actionIntent(ACTION_NEXT, 3, flags)
		val stopIntent = actionIntent(ACTION_STOP, 4, flags)
		val previousAction = Notification.Action.Builder(
			R.drawable.ic_previous,
			"Previous",
			previousIntent
		).build()
		val toggleIcon = if (playing) {
			R.drawable.ic_pause
		} else {
			R.drawable.ic_play
		}
		val toggleAction = Notification.Action.Builder(
			toggleIcon,
			if (playing) "Pause" else "Play",
			toggleIntent
		).build()
		val nextAction = Notification.Action.Builder(
			R.drawable.ic_next,
			"Next",
			nextIntent
		).build()
		val stopAction = Notification.Action.Builder(
			R.drawable.ic_stop,
			"Stop",
			stopIntent
		).build()
		val style = Notification.MediaStyle()
		.setMediaSession(mediaSession.sessionToken)
		.setShowActionsInCompactView(0, 1, 2)
		val builder = Notification.Builder(this, CHANNEL_ID)
		.setSmallIcon(R.drawable.ic_stat_legato)
		.setContentTitle(title)
		.setContentText(text)
		.setContentIntent(contentIntent)
		.setDeleteIntent(stopIntent)
		.setVisibility(Notification.VISIBILITY_PUBLIC)
		.setOnlyAlertOnce(true)
		.setShowWhen(false)
		.setOngoing(playing)
		.addAction(previousAction)
		.addAction(toggleAction)
		.addAction(nextAction)
		.addAction(stopAction)
		.setStyle(style)
		builder.setSubText(if (durationMs > 0) "Legato" else null)
		return builder.build()
	}

	private fun actionIntent(action: String, requestCode: Int, flags: Int): PendingIntent {
		val intent = Intent(this, PlaybackService::class.java).setAction(action)
		return PendingIntent.getService(this, requestCode, intent, flags)
	}

	private fun startForegroundNotification(notification: Notification) {
		if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
			startForeground(
				NOTIFICATION_ID,
				notification,
				ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
			)
		} else {
			startForeground(NOTIFICATION_ID, notification)
		}
	}

	private fun registerNoisyReceiver() {
		val filter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
		if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
			registerReceiver(noisyReceiver, filter, Context.RECEIVER_NOT_EXPORTED)
		} else {
			registerReceiver(noisyReceiver, filter)
		}
	}

	private fun updateWakeLock(playing: Boolean) {
		if (playing) {
			if (wakeLock == null) {
				val powerManager = getSystemService(Context.POWER_SERVICE) as PowerManager
				wakeLock = powerManager.newWakeLock(
					PowerManager.PARTIAL_WAKE_LOCK,
					"Legato:Playback"
				).apply {
					setReferenceCounted(false)
					acquire()
				}
			}
		} else {
			releaseWakeLock()
		}
	}

	private fun releaseWakeLock() {
		try {
			wakeLock?.let { if (it.isHeld) it.release() }
		} catch (_: Exception) {
		}
		wakeLock = null
	}

	private fun handleFocusChange(change: Int) {
		when (change) {
			AudioManager.AUDIOFOCUS_LOSS -> {
				if (currentPlaying) {
					pauseForFocus = true
					resumeOnFocusGain = false
					LegatoBridge.nativeMediaCommand("pause", 0L)
				}
			}
			AudioManager.AUDIOFOCUS_LOSS_TRANSIENT,
			AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK -> {
				if (currentPlaying) {
					pauseForFocus = true
					resumeOnFocusGain = true
					LegatoBridge.nativeMediaCommand("pause", 0L)
				}
			}
			AudioManager.AUDIOFOCUS_GAIN -> {
				if (resumeOnFocusGain) {
					resumeOnFocusGain = false
					pauseForFocus = false
					LegatoBridge.nativeMediaCommand("play", 0L)
				}
			}
		}
	}

	private fun updateAudioFocus(playing: Boolean) {
		if (playing) {
			pauseForFocus = false
			resumeOnFocusGain = false
			if (!focusRequested) {
				val attributes = AudioAttributes.Builder()
				.setUsage(AudioAttributes.USAGE_MEDIA)
				.setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
				.build()
				val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
				.setAudioAttributes(attributes)
				.setOnAudioFocusChangeListener { change -> handleFocusChange(change) }
				.build()
				audioFocusRequest = request
				val result = audioManager.requestAudioFocus(request)
				focusRequested = result == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
			}
		} else if (focusRequested && !pauseForFocus) {
			abandonFocus()
		}
	}

	private fun abandonFocus() {
		val request = audioFocusRequest
		if (focusRequested && request != null) {
			audioManager.abandonAudioFocusRequest(request)
		}
		focusRequested = false
		pauseForFocus = false
	}
}
