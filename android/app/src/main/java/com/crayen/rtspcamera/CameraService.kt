package com.crayen.rtspcamera

import android.Manifest
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleService
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Keeps the camera running, with the screen off and without the app open. */
class CameraService : LifecycleService() {
    private var job: Job? = null
    private var releaseLocks: () -> Unit = {}

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        super.onStartCommand(intent, flags, startId)
        if (intent?.action == ACTION_STOP) {
            stop()
        } else if (job == null) {
            start(intent?.getIntExtra(EXTRA_ROTATION, 0) ?: 0)
        }
        return START_NOT_STICKY
    }

    private fun start(rotation: Int) {
        CameraState.current.value = CameraState(phase = Phase.STARTING)
        try {
            enterForeground()
        } catch (error: Exception) {
            Log.w(TAG, "Not allowed to run", error)
            CameraState.current.value =
                CameraState(problem = Problem.Other(error.message.orEmpty()))
            stopSelf()
            return
        }
        releaseLocks = acquireLocks()
        job = lifecycleScope.launch {
            launch { updateNotification() }
            try {
                run(rotation)
            } catch (failure: StartException) {
                Log.w(TAG, "Cannot run the camera: ${failure.problem}", failure)
                CameraState.current.update { CameraState(problem = failure.problem) }
                stopSelf()
            }
        }
    }

    /** Runs sessions until cancelled, a new one for each change of settings. */
    private suspend fun run(rotation: Int) {
        val settings = SettingsStore.get(this).settings
        val restarts = MutableStateFlow(0)
        combine(settings.map { it.stream }.distinctUntilChanged(), restarts, ::Pair)
            .collectLatest { (stream, _) ->
                val session = CameraSession(this, this, stream, rotation) { error ->
                    Log.e(TAG, "The stream broke", error)
                    lifecycleScope.launch {
                        delay(RESTART_DELAY_MS)
                        restarts.value++
                    }
                }
                try {
                    session.start()
                    coroutineScope {
                        launch {
                            settings.map { it.lens to it.torch }.distinctUntilChanged()
                                .collect(LensAndTorch(session)::apply)
                        }
                    }
                } finally {
                    withContext(NonCancellable) { session.stop() }
                }
            }
    }

    private class LensAndTorch(private val session: CameraSession) {
        private var lens: Lens? = null

        fun apply(choice: Pair<Lens, Boolean>) {
            if (choice.first != lens) {
                session.useLens(choice.first)
                lens = choice.first
            }
            session.useTorch(choice.second)
        }
    }

    private fun stop() {
        val running = job
        if (running == null) {
            stopSelf()
            return
        }
        CameraState.current.update { it.copy(phase = Phase.STOPPING) }
        lifecycleScope.launch {
            running.cancelAndJoin()
            CameraState.current.value = CameraState()
            SettingsStore.get(this@CameraService).update { it.copy(torch = false) }
            stopSelf()
        }
    }

    override fun onDestroy() {
        releaseLocks()
        if (CameraState.current.value.phase != Phase.STOPPED) {
            CameraState.current.value = CameraState()
        }
        super.onDestroy()
    }

    /** The Wi-Fi lock type is deprecated, but its successor needs the screen on. */
    @Suppress("DEPRECATION")
    @SuppressLint("WakelockTimeout")
    private fun acquireLocks(): () -> Unit {
        val wake = getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "RtspCamera:stream")
        val wifi = applicationContext.getSystemService(WifiManager::class.java)
        val wifiLock = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "RtspCamera")
        val multicast = wifi.createMulticastLock("RtspCamera")
        wake.acquire()
        wifiLock.acquire()
        multicast.acquire()
        return {
            multicast.release()
            wifiLock.release()
            wake.release()
        }
    }

    private fun enterForeground() {
        val channel = NotificationChannel(
            CHANNEL, getString(R.string.channel_camera), NotificationManager.IMPORTANCE_LOW,
        )
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        val microphone = ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO)
        var types = 0
        if (Build.VERSION.SDK_INT >= 30) {
            types = ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA
            if (microphone == PackageManager.PERMISSION_GRANTED) {
                types = types or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            }
        }
        ServiceCompat.startForeground(this, NOTIFICATION, notification(null, 0), types)
    }

    private suspend fun updateNotification() {
        val manager = getSystemService(NotificationManager::class.java)
        val viewers = CameraState.current.map { it.viewers }.distinctUntilChanged()
        val port = SettingsStore.get(this).settings.map { it.port }.distinctUntilChanged()
        combine(localAddress(this), port, viewers) { address, rtspPort, count ->
            notification(address?.let { streamAddress(it, rtspPort) }, count)
        }.collect { manager.notify(NOTIFICATION, it) }
    }

    private fun notification(address: String?, viewers: Int): Notification {
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val stop = PendingIntent.getService(this, 1, stopIntent(this), PendingIntent.FLAG_IMMUTABLE)
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_videocam)
            .setContentTitle(getString(R.string.notification_title))
            .setContentText(address ?: getString(R.string.notification_no_network))
            .setSubText(
                if (viewers == 0) null
                else resources.getQuantityString(R.plurals.viewers, viewers, viewers),
            )
            .setContentIntent(open)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .addAction(0, getString(R.string.stop), stop)
            .build()
    }

    companion object {
        private const val TAG = "CameraService"
        private const val CHANNEL = "camera"
        private const val NOTIFICATION = 1
        private const val ACTION_STOP = "stop"
        private const val EXTRA_ROTATION = "rotation"
        private const val RESTART_DELAY_MS = 2_000L

        /** [rotation] is how the phone is held, in degrees from portrait. */
        fun start(context: Context, rotation: Int) {
            val intent = Intent(context, CameraService::class.java).putExtra(EXTRA_ROTATION, rotation)
            ContextCompat.startForegroundService(context, intent)
        }

        fun stop(context: Context) {
            context.startService(stopIntent(context))
        }

        private fun stopIntent(context: Context) =
            Intent(context, CameraService::class.java).setAction(ACTION_STOP)
    }
}

/** The address viewers use, without the login. */
fun streamAddress(host: String, port: Int) = "rtsp://$host:$port/live"
