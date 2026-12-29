package com.crayen.rtspcamera

import android.app.Activity
import android.view.OrientationEventListener
import android.view.Surface
import androidx.core.content.ContextCompat
import kotlin.coroutines.resume
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull

/**
 * How the phone is held, in degrees as in `Surface.ROTATION_*`. Asks the
 * sensor, as the screen may be locked to portrait; a phone lying flat has no
 * answer, so then the screen's rotation counts.
 */
suspend fun phoneRotation(activity: Activity): Int {
    val sensed = withTimeoutOrNull(600) {
        suspendCancellableCoroutine { continuation ->
            val listener = object : OrientationEventListener(activity) {
                override fun onOrientationChanged(orientation: Int) {
                    if (orientation == ORIENTATION_UNKNOWN) return
                    disable()
                    // The sensor counts clockwise, the screen the other way.
                    val quarter = (orientation + 45) / 90 % 4
                    if (continuation.isActive) continuation.resume((360 - quarter * 90) % 360)
                }
            }
            if (!listener.canDetectOrientation()) {
                if (continuation.isActive) continuation.resume(null)
                return@suspendCancellableCoroutine
            }
            listener.enable()
            continuation.invokeOnCancellation { listener.disable() }
        }
    }
    @Suppress("DEPRECATION")
    val display = ContextCompat.getDisplayOrDefault(activity).rotation
    return sensed ?: when (display) {
        Surface.ROTATION_90 -> 90
        Surface.ROTATION_180 -> 180
        Surface.ROTATION_270 -> 270
        else -> 0
    }
}
