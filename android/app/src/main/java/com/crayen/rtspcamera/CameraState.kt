package com.crayen.rtspcamera

import kotlinx.coroutines.flow.MutableStateFlow

/** Why the camera is not running. */
sealed interface Problem {
    data object NoPermission : Problem
    data object NoCamera : Problem
    data object Encoder : Problem
    data class PortInUse(val port: Int) : Problem
    data class Other(val detail: String) : Problem
}

/** What goes wrong while the camera keeps running. */
sealed interface Warning {
    data object CameraBusy : Warning
    data object NoMicrophone : Warning
    data class Camera(val code: Int) : Warning
}

enum class Phase { STOPPED, STARTING, RUNNING, STOPPING }

data class CameraState(
    val phase: Phase = Phase.STOPPED,
    val problem: Problem? = null,
    val cameraWarning: Warning? = null,
    val soundWarning: Warning? = null,
    val viewers: Int = 0,
    val talking: Boolean = false,
    val onvifPort: Int = 0,
    /** Size of the picture viewers get. */
    val width: Int = 0,
    val height: Int = 0,
    val hasTorch: Boolean = false,
    val hasBothLenses: Boolean = true,
) {
    companion object {
        /** Written by [CameraService], shown by the screens. */
        val current = MutableStateFlow(CameraState())
    }
}

class StartException(val problem: Problem, cause: Throwable? = null) : Exception(cause)
