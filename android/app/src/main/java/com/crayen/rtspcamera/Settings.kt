package com.crayen.rtspcamera

import android.content.Context
import android.os.Build
import androidx.core.content.edit
import com.crayen.rtspcamera.bridge.CameraControl
import java.security.SecureRandom
import java.util.UUID
import kotlin.enums.enumEntries
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

enum class Lens { BACK, FRONT }

/** Picture sizes, as encoders name them. Widths are multiples of 16. */
enum class Resolution(val label: String, val long: Int, val short: Int) {
    SD("480p", 848, 480),
    HD("720p", 1280, 720),
    FULL_HD("1080p", 1920, 1080),
}

/** How the phone is mounted. [rotation] is in degrees, as in `Surface.ROTATION_*`. */
enum class PictureOrientation(val rotation: Int?) {
    AUTO(null),
    PORTRAIT(0),
    LANDSCAPE(90),
    LANDSCAPE_FLIPPED(270),
}

data class Settings(
    val uuid: String,
    val name: String,
    val username: String,
    val password: String,
    val port: Int = 8554,
    val lens: Lens = Lens.BACK,
    val torch: Boolean = false,
    val resolution: Resolution = Resolution.HD,
    val fps: Int = 30,
    val bitrate: Int = 2_500_000,
    val orientation: PictureOrientation = PictureOrientation.AUTO,
    val microphone: Boolean = true,
    val talkback: Boolean = true,
    val discovery: Boolean = true,
    val keepScreenOn: Boolean = false,
    val standbyWhenIdle: Boolean = true,
) {
    /** What cannot change without restarting the stream. */
    val stream: Settings get() = copy(lens = Lens.BACK, torch = false, keepScreenOn = false, standbyWhenIdle = true)

    companion object {
        val FPS_CHOICES = listOf(15, 24, 30)
        val BITRATE_CHOICES = listOf(1_000_000, 2_500_000, 5_000_000, 8_000_000)

        /** Other ports are taken by ONVIF or closed to apps. */
        fun isPortAllowed(port: Int) = port in 1024..65535 && port !in listOf(2020, 8000, 8080)
    }
}

/** The app's settings, kept in private storage. */
class SettingsStore private constructor(context: Context) {
    private val preferences = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    private val state = MutableStateFlow(load())
    val settings: StateFlow<Settings> = state.asStateFlow()

    init {
        // Keeps what was generated on first launch.
        save(state.value)
    }

    /** The screens and viewers may both change settings, on different threads. */
    @Synchronized
    fun update(change: (Settings) -> Settings) {
        val previous = state.value
        val changed = change(previous)
        state.value = changed
        // The torch is never persisted, so toggling it needs no disk write.
        if (changed.copy(torch = false) != previous.copy(torch = false)) {
            save(changed)
        }
    }

    /** Does what a viewer asked for. Returns whether it is possible. */
    @Synchronized
    fun apply(control: CameraControl): Boolean {
        // Switching to the front camera turns the flash off.
        if (control == CameraControl.FLASH_ON && state.value.lens == Lens.FRONT) return false
        update {
            when (control) {
                CameraControl.REAR_CAMERA -> it.copy(lens = Lens.BACK)
                CameraControl.FRONT_CAMERA -> it.copy(lens = Lens.FRONT, torch = false)
                CameraControl.FLASH_ON -> it.copy(torch = true)
                CameraControl.FLASH_OFF -> it.copy(torch = false)
            }
        }
        return true
    }

    private fun load(): Settings {
        val defaults = Settings(
            uuid = UUID.randomUUID().toString(),
            name = Build.MODEL,
            username = "admin",
            password = randomPassword(),
        )
        return with(preferences) {
            val loadedPort = getInt("port", defaults.port)
            val loadedFps = getInt("fps", defaults.fps)
            val loadedBitrate = getInt("bitrate", defaults.bitrate)
            defaults.copy(
                uuid = getString("uuid", null) ?: defaults.uuid,
                name = getString("name", null) ?: defaults.name,
                username = getString("username", null) ?: defaults.username,
                password = getString("password", null) ?: defaults.password,
                port = loadedPort.takeIf(Settings::isPortAllowed) ?: defaults.port,
                lens = enumOf(getString("lens", null), defaults.lens),
                resolution = enumOf(getString("resolution", null), defaults.resolution),
                fps = loadedFps.takeIf { it in Settings.FPS_CHOICES } ?: defaults.fps,
                bitrate = loadedBitrate.takeIf { it in Settings.BITRATE_CHOICES }
                    ?: defaults.bitrate,
                orientation = enumOf(getString("orientation", null), defaults.orientation),
                microphone = getBoolean("microphone", defaults.microphone),
                talkback = getBoolean("talkback", defaults.talkback),
                discovery = getBoolean("discovery", defaults.discovery),
                keepScreenOn = getBoolean("keepScreenOn", defaults.keepScreenOn),
                standbyWhenIdle = getBoolean("standbyWhenIdle", defaults.standbyWhenIdle),
            )
        }
    }

    /** The torch is not kept: it should not come on by itself. */
    private fun save(settings: Settings) = preferences.edit {
        putString("uuid", settings.uuid)
        putString("name", settings.name)
        putString("username", settings.username)
        putString("password", settings.password)
        putInt("port", settings.port)
        putString("lens", settings.lens.name)
        putString("resolution", settings.resolution.name)
        putInt("fps", settings.fps)
        putInt("bitrate", settings.bitrate)
        putString("orientation", settings.orientation.name)
        putBoolean("microphone", settings.microphone)
        putBoolean("talkback", settings.talkback)
        putBoolean("discovery", settings.discovery)
        putBoolean("keepScreenOn", settings.keepScreenOn)
        putBoolean("standbyWhenIdle", settings.standbyWhenIdle)
    }

    companion object {
        @Volatile private var instance: SettingsStore? = null

        fun get(context: Context): SettingsStore = instance ?: synchronized(this) {
            instance ?: SettingsStore(context.applicationContext).also { instance = it }
        }

        private inline fun <reified T : Enum<T>> enumOf(name: String?, default: T): T =
            enumEntries<T>().find { it.name == name } ?: default

        private fun randomPassword(): String {
            // Without characters that are easily confused when typed.
            val alphabet = "abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789"
            val random = SecureRandom()
            return String(CharArray(12) { alphabet[random.nextInt(alphabet.length)] })
        }
    }
}
