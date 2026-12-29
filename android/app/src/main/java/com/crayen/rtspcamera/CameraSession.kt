package com.crayen.rtspcamera

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.hardware.camera2.CameraCharacteristics
import android.os.Build
import android.util.Log
import android.util.Range
import android.util.Size
import android.view.Surface
import androidx.annotation.OptIn
import androidx.camera.camera2.interop.ExperimentalCamera2Interop
import androidx.camera.camera2.interop.cameraCharacteristics
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.CameraState as DeviceState
import androidx.camera.core.Preview
import androidx.camera.core.resolutionselector.AspectRatioStrategy
import androidx.camera.core.resolutionselector.ResolutionSelector
import androidx.camera.core.resolutionselector.ResolutionStrategy
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.lifecycle.awaitInstance
import androidx.core.content.ContextCompat
import androidx.lifecycle.LifecycleOwner
import com.crayen.rtspcamera.bridge.CameraBridge
import com.crayen.rtspcamera.bridge.CameraControl
import com.crayen.rtspcamera.bridge.CameraDelegate
import com.crayen.rtspcamera.bridge.CameraError
import com.crayen.rtspcamera.bridge.CameraSettings
import com.crayen.rtspcamera.media.Microphone
import com.crayen.rtspcamera.media.Speaker
import com.crayen.rtspcamera.media.VideoEncoder
import com.crayen.rtspcamera.media.VideoPipeline
import com.crayen.rtspcamera.media.VideoSettings
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext

/**
 * One run of the camera with fixed [settings]: server, video, sound and
 * talkback. Use it from the main thread; [stop] it even when [start] failed.
 */
class CameraSession(
    private val context: Context,
    private val owner: LifecycleOwner,
    private val settings: Settings,
    phoneRotation: Int,
    private val onBroken: (Exception) -> Unit,
) {
    private val rotation = settings.orientation.rotation ?: phoneRotation
    private val video = with(settings.resolution) {
        val portrait = rotation % 180 == 0
        VideoSettings(
            width = if (portrait) short else long,
            height = if (portrait) long else short,
            fps = settings.fps,
            bitrate = settings.bitrate,
        )
    }

    // Read by callbacks on other threads.
    @Volatile private var bridge: CameraBridge? = null
    @Volatile private var encoder: VideoEncoder? = null
    @Volatile private var pipeline: VideoPipeline? = null
    private var microphone: Microphone? = null
    private val speaker = Speaker { count ->
        bridge?.readTalkback(count.toUInt()) ?: ShortArray(count)
    }
    private var cameras: ProcessCameraProvider? = null
    private var camera: Camera? = null

    private val hasBothLenses = hasFeature(PackageManager.FEATURE_CAMERA) &&
        hasFeature(PackageManager.FEATURE_CAMERA_FRONT)
    private val hasFlash = hasFeature(PackageManager.FEATURE_CAMERA_FLASH)

    private val delegate = object : CameraDelegate {
        override fun onKeyframeNeeded() {
            encoder?.requestKeyframe()
        }

        override fun onSnapshotNeeded(id: ULong) {
            pipeline?.takeSnapshot(id.toLong())
        }

        override fun onTalkbackChanged(talking: Boolean) {
            speaker.setTalking(talking)
            CameraState.current.update { it.copy(talking = talking) }
        }

        override fun onControl(control: CameraControl): Boolean {
            if (control == CameraControl.FLASH_ON && !hasFlash) return false
            return SettingsStore.get(context).apply(control)
        }

        override fun onViewersChanged(viewers: UInt) {
            CameraState.current.update { it.copy(viewers = viewers.toInt()) }
        }
    }

    /** Throws [StartException] when the camera cannot run. */
    suspend fun start() {
        val withSound = settings.microphone && isGranted(Manifest.permission.RECORD_AUDIO)
        withContext(Dispatchers.IO) {
            startServer(withSound)
            startVideo()
            if (withSound) startMicrophone()
        }
        PreviewHost.setPipeline(pipeline)
        cameras = try {
            ProcessCameraProvider.awaitInstance(context)
        } catch (error: Exception) {
            throw StartException(Problem.Other(error.message.orEmpty()), error)
        }
        val soundWarning = Warning.NoMicrophone.takeIf { settings.microphone && microphone == null }
        CameraState.current.update {
            it.copy(
                phase = Phase.RUNNING,
                problem = null,
                soundWarning = soundWarning,
                onvifPort = bridge?.httpPort()?.toInt() ?: 0,
                width = video.width,
                height = video.height,
                hasBothLenses = hasBothLenses,
            )
        }
    }

    private fun isGranted(permission: String) =
        ContextCompat.checkSelfPermission(context, permission) == PackageManager.PERMISSION_GRANTED

    private fun hasFeature(name: String) = context.packageManager.hasSystemFeature(name)

    private fun startServer(withSound: Boolean) {
        bridge = try {
            CameraBridge(
                CameraSettings(
                    name = settings.name,
                    manufacturer = Build.MANUFACTURER,
                    model = Build.MODEL,
                    version = BuildConfig.VERSION_NAME,
                    uuid = settings.uuid,
                    username = settings.username,
                    password = settings.password,
                    rtspPort = settings.port.toUShort(),
                    discovery = settings.discovery,
                    talkback = settings.talkback,
                    audio = withSound,
                    bothLenses = hasBothLenses,
                    flash = hasFlash,
                ),
                delegate,
            )
        } catch (error: CameraError.PortInUse) {
            throw StartException(Problem.PortInUse(error.port.toInt()), error)
        } catch (error: CameraError.Failed) {
            throw StartException(Problem.Other(error.detail), error)
        }
    }

    private fun startVideo() {
        try {
            val encoder = VideoEncoder(
                video,
                onConfig = { config ->
                    bridge?.setVideoFormat(
                        video.width.toUInt(),
                        video.height.toUInt(),
                        video.fps.toUInt(),
                        video.bitrate.toUInt(),
                        config,
                    )
                    pipeline?.markEncoderConfigured()
                },
                onFrame = { ptsUs, keyframe, data ->
                    bridge?.pushVideo(ptsUs.toULong(), keyframe, data)
                },
                onFailure = onBroken,
            )
            this.encoder = encoder
            pipeline = VideoPipeline(
                video,
                rotation,
                encoder,
                onSnapshot = { id, jpeg -> bridge?.deliverSnapshot(id.toULong(), jpeg) },
                onFailure = onBroken,
            )
        } catch (error: Exception) {
            throw StartException(Problem.Encoder, error)
        }
    }

    private fun startMicrophone() {
        if (ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            bridge?.disableAudio()
            return
        }
        microphone = try {
            Microphone(
                onFormat = { config ->
                    bridge?.setAudioFormat(config, Microphone.SAMPLE_RATE.toUInt(), 1u)
                },
                onFrame = { ptsUs, data -> bridge?.pushAudio(ptsUs.toULong(), data) },
                onFailure = { error ->
                    Log.w(TAG, "Microphone failed", error)
                    bridge?.disableAudio()
                    CameraState.current.update { it.copy(soundWarning = Warning.NoMicrophone) }
                },
            )
        } catch (error: Exception) {
            // Video alone is still worth having. A SecurityException lands
            // here too, when the permission was just taken away.
            Log.w(TAG, "No microphone", error)
            bridge?.disableAudio()
            null
        }
    }

    /** Points the stream at [lens], or at the only camera there is. */
    @OptIn(ExperimentalCamera2Interop::class)
    fun useLens(lens: Lens) {
        val cameras = cameras ?: return
        val pipeline = pipeline ?: return
        val choices = listOf(lens, if (lens == Lens.BACK) Lens.FRONT else Lens.BACK)
        val selected = choices.firstOrNull { cameras.hasCamera(it.selector) }
            ?: throw StartException(Problem.NoCamera)
        val realtimeTimestamps = runCatching {
            val info = selected.selector.filter(cameras.availableCameraInfos).firstOrNull()
            val source = info?.cameraCharacteristics
                ?.get(CameraCharacteristics.SENSOR_INFO_TIMESTAMP_SOURCE)
            source?.let { it == CameraCharacteristics.SENSOR_INFO_TIMESTAMP_SOURCE_REALTIME }
        }.getOrNull()

        val resolution = settings.resolution
        val preview = Preview.Builder()
            .setTargetRotation(Surface.ROTATION_0)
            .setTargetFrameRate(Range(settings.fps, settings.fps))
            .setResolutionSelector(
                ResolutionSelector.Builder()
                    .setAspectRatioStrategy(AspectRatioStrategy.RATIO_16_9_FALLBACK_AUTO_STRATEGY)
                    .setResolutionStrategy(
                        ResolutionStrategy(
                            Size(resolution.long, resolution.short),
                            ResolutionStrategy.FALLBACK_RULE_CLOSEST_LOWER_THEN_HIGHER,
                        ),
                    )
                    .build(),
            )
            .build()
        val direct = Runnable::run
        preview.setSurfaceProvider(direct) { request ->
            pipeline.connect(request.resolution, selected == Lens.FRONT, realtimeTimestamps) { surface ->
                request.provideSurface(surface, direct) { pipeline.disconnect(surface) }
            }
        }
        camera?.cameraInfo?.cameraState?.removeObservers(owner)
        cameras.unbindAll()
        val camera = try {
            cameras.bindToLifecycle(owner, selected.selector, preview)
        } catch (error: IllegalArgumentException) {
            throw StartException(Problem.Other(error.message.orEmpty()), error)
        }
        this.camera = camera
        CameraState.current.update { it.copy(hasTorch = camera.cameraInfo.hasFlashUnit()) }
        camera.cameraInfo.cameraState.observe(owner) { state ->
            val warning = when (val code = state.error?.code) {
                null -> null
                DeviceState.ERROR_CAMERA_IN_USE,
                DeviceState.ERROR_MAX_CAMERAS_IN_USE -> Warning.CameraBusy
                else -> Warning.Camera(code)
            }
            CameraState.current.update { it.copy(cameraWarning = warning) }
        }
    }

    fun useTorch(on: Boolean) {
        val camera = camera ?: return
        if (camera.cameraInfo.hasFlashUnit()) camera.cameraControl.enableTorch(on)
    }

    fun setStandby(standby: Boolean) {
        encoder?.active = !standby
        pipeline?.setStandby(standby)
        microphone?.setActive(!standby)
        if (!standby) {
            encoder?.requestKeyframe()
        }
    }

    suspend fun stop() {
        camera?.cameraInfo?.cameraState?.removeObservers(owner)
        cameras?.unbindAll()
        PreviewHost.setPipeline(null)
        withContext(Dispatchers.IO) {
            microphone?.stop()
            pipeline?.release()
            encoder?.release()
            bridge?.stop()
            speaker.stop()
            // Nothing calls into the server any more.
            bridge?.close()
            bridge = null
        }
        CameraState.current.update {
            if (it.phase == Phase.STARTING && it.problem == null) {
                CameraState(
                    phase = Phase.STARTING,
                    width = it.width,
                    height = it.height,
                    hasBothLenses = hasBothLenses,
                )
            } else {
                CameraState(phase = it.phase, problem = it.problem)
            }
        }
    }

    private val Lens.selector
        get() = when (this) {
            Lens.BACK -> CameraSelector.DEFAULT_BACK_CAMERA
            Lens.FRONT -> CameraSelector.DEFAULT_FRONT_CAMERA
        }

    private companion object {
        const val TAG = "CameraSession"
    }
}
