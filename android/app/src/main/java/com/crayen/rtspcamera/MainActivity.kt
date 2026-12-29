package com.crayen.rtspcamera

import android.Manifest
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.util.Log
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts.RequestMultiplePermissions
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import com.crayen.rtspcamera.ui.AppTheme
import com.crayen.rtspcamera.ui.MainScreen
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val askPermissions = registerForActivityResult(RequestMultiplePermissions()) {
        if (isGranted(Manifest.permission.CAMERA)) {
            startCamera()
        } else {
            CameraState.current.value = CameraState(problem = Problem.NoPermission)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Light icons, as the app is always dark.
        val bars = SystemBarStyle.dark(Color.TRANSPARENT)
        enableEdgeToEdge(bars, bars)
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                combine(
                    CameraState.current.map { it.phase == Phase.RUNNING }.distinctUntilChanged(),
                    SettingsStore.get(this@MainActivity).settings
                        .map { it.keepScreenOn }.distinctUntilChanged(),
                ) { running, keepOn -> running && keepOn }
                    .distinctUntilChanged()
                    .collect { keepOn ->
                        if (keepOn) {
                            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                        } else {
                            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                        }
                    }
            }
        }
        setContent {
            AppTheme {
                MainScreen(
                    onStart = ::requestStart,
                    onStop = { CameraService.stop(this) },
                )
            }
        }
    }

    private fun isGranted(permission: String) =
        ContextCompat.checkSelfPermission(this, permission) == PackageManager.PERMISSION_GRANTED

    /** Only the camera is required; sound and the notification are extras. */
    private fun requestStart() {
        val wanted = buildList {
            add(Manifest.permission.CAMERA)
            if (SettingsStore.get(this@MainActivity).settings.value.microphone) {
                add(Manifest.permission.RECORD_AUDIO)
            }
            if (Build.VERSION.SDK_INT >= 33) add(Manifest.permission.POST_NOTIFICATIONS)
        }
        val missing = wanted.filterNot(::isGranted)
        if (missing.isEmpty()) startCamera() else askPermissions.launch(missing.toTypedArray())
    }

    private fun startCamera() {
        CameraState.current.value = CameraState(phase = Phase.STARTING)
        lifecycleScope.launch {
            val rotation = phoneRotation(this@MainActivity)
            try {
                CameraService.start(this@MainActivity, rotation)
            } catch (error: IllegalStateException) {
                // The app was left meanwhile; Android starts cameras only
                // for apps on the screen.
                Log.w("MainActivity", "Not started", error)
                CameraState.current.value = CameraState()
            }
        }
    }
}
