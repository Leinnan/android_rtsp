package com.crayen.rtspcamera.ui

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.PersistableBundle
import android.os.PowerManager
import android.provider.Settings as SystemSettings
import android.widget.Toast
import androidx.compose.foundation.AndroidExternalSurface
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.IconToggleButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.crayen.rtspcamera.CameraState
import com.crayen.rtspcamera.Lens
import com.crayen.rtspcamera.Phase
import com.crayen.rtspcamera.PreviewHost
import com.crayen.rtspcamera.Problem
import com.crayen.rtspcamera.R
import com.crayen.rtspcamera.Settings
import com.crayen.rtspcamera.SettingsStore
import com.crayen.rtspcamera.Warning
import com.crayen.rtspcamera.localAddress
import com.crayen.rtspcamera.streamAddress

@Composable
fun MainScreen(onStart: () -> Unit, onStop: () -> Unit) {
    val context = LocalContext.current
    val store = remember { SettingsStore.get(context) }
    val settings by store.settings.collectAsStateWithLifecycle()
    val state by CameraState.current.collectAsStateWithLifecycle()
    val addresses = remember { localAddress(context) }
    val address by addresses.collectAsStateWithLifecycle(initialValue = null)
    var showSettings by rememberSaveable { mutableStateOf(false) }
    var showQr by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(address) {
        if (address == null) showQr = false
    }

    val panel: @Composable (Modifier) -> Unit = { modifier ->
        Column(
            modifier.verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Controls(
                state = state,
                settings = settings,
                onStart = onStart,
                onStop = onStop,
                onTorch = { on -> store.update { it.copy(torch = on) } },
                onSwitchCamera = {
                    store.update {
                        val other = if (it.lens == Lens.BACK) Lens.FRONT else Lens.BACK
                        it.copy(lens = other, torch = false)
                    }
                },
                onSettings = { showSettings = true },
            )
            Messages(state)
            ConnectionCard(settings, state, address, onQr = { showQr = true })
        }
    }

    BoxWithConstraints(
        Modifier
            .fillMaxSize()
            .safeDrawingPadding()
            .padding(16.dp),
    ) {
        if (maxWidth > maxHeight) {
            Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                PreviewBox(state, Modifier.weight(1f).fillMaxHeight())
                panel(Modifier.weight(1f).fillMaxHeight())
            }
        } else {
            val previewHeight = maxHeight * 0.45f
            Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                PreviewBox(state, Modifier.fillMaxWidth().height(previewHeight))
                panel(Modifier.weight(1f).fillMaxWidth())
            }
        }
    }

    if (showSettings) {
        SettingsSheet(
            settings = settings,
            running = state.phase == Phase.RUNNING,
            onSave = { changed ->
                // The lens and torch have buttons of their own.
                store.update { changed.copy(lens = it.lens, torch = it.torch) }
                showSettings = false
            },
            onDismiss = { showSettings = false },
        )
    }
    val host = address
    if (showQr && host != null) {
        AlertDialog(
            onDismissRequest = { showQr = false },
            confirmButton = {
                TextButton(onClick = { showQr = false }) { Text(stringResource(R.string.close)) }
            },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    QrCode(addressWithLogin(settings, host), Modifier.fillMaxWidth().aspectRatio(1f))
                    Text(stringResource(R.string.qr_note))
                }
            },
        )
    }
}

private fun addressWithLogin(settings: Settings, host: String): String {
    val login = "${Uri.encode(settings.username)}:${Uri.encode(settings.password)}"
    return streamAddress("$login@$host", settings.port)
}

/** What viewers see, or a note that the camera is off. */
@Composable
private fun PreviewBox(state: CameraState, modifier: Modifier) {
    Box(
        modifier.clip(RoundedCornerShape(16.dp)).background(Color.Black),
        contentAlignment = Alignment.Center,
    ) {
        if (state.phase == Phase.RUNNING && state.height > 0) {
            val ratio = state.width.toFloat() / state.height
            BoxWithConstraints(contentAlignment = Alignment.Center) {
                val wide = maxWidth / maxHeight > ratio
                AndroidExternalSurface(Modifier.aspectRatio(ratio, matchHeightConstraintsFirst = wide)) {
                    onSurface { surface, width, height ->
                        PreviewHost.show(surface, width, height)
                        surface.onChanged { newWidth, newHeight ->
                            PreviewHost.show(this, newWidth, newHeight)
                        }
                        surface.onDestroyed { PreviewHost.hide(this) }
                    }
                }
            }
        } else {
            val text = if (state.phase == Phase.STARTING) R.string.starting else R.string.preview_off
            Text(stringResource(text), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun Controls(
    state: CameraState,
    settings: Settings,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onTorch: (Boolean) -> Unit,
    onSwitchCamera: () -> Unit,
    onSettings: () -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        val running = state.phase == Phase.RUNNING
        val label = when (state.phase) {
            Phase.STOPPED -> R.string.start
            Phase.STARTING -> R.string.starting
            Phase.RUNNING -> R.string.stop
            Phase.STOPPING -> R.string.stopping
        }
        Button(
            onClick = if (running) onStop else onStart,
            enabled = running || state.phase == Phase.STOPPED,
            modifier = Modifier.weight(1f).heightIn(min = 52.dp),
            colors = if (running) {
                ButtonDefaults.buttonColors(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                )
            } else {
                ButtonDefaults.buttonColors()
            },
        ) {
            Text(stringResource(label))
        }
        if (running && state.hasTorch) {
            IconToggleButton(checked = settings.torch, onCheckedChange = onTorch) {
                Symbol(R.drawable.ic_torch, stringResource(R.string.torch))
            }
        }
        if (running && state.hasBothLenses) {
            IconButton(onClick = onSwitchCamera) {
                Symbol(R.drawable.ic_switch_camera, stringResource(R.string.switch_camera))
            }
        }
        IconButton(onClick = onSettings) {
            Symbol(R.drawable.ic_settings, stringResource(R.string.settings))
        }
    }
}

@Composable
private fun Symbol(icon: Int, description: String) {
    Icon(painterResource(icon), contentDescription = description, Modifier.size(24.dp))
}

@Composable
private fun Messages(state: CameraState) {
    val context = LocalContext.current
    state.problem?.let { problem ->
        val text = when (problem) {
            Problem.NoPermission -> stringResource(R.string.error_permission)
            Problem.NoCamera -> stringResource(R.string.error_no_camera)
            Problem.Encoder -> stringResource(R.string.error_encoder)
            is Problem.PortInUse -> stringResource(R.string.error_port, problem.port)
            is Problem.Other -> stringResource(R.string.error_other, problem.detail)
        }
        MessageCard(text) {
            if (problem == Problem.NoPermission) {
                TextButton(onClick = { openAppSettings(context) }) {
                    Text(stringResource(R.string.open_app_settings))
                }
            }
        }
    }
    for (warning in listOfNotNull(state.cameraWarning, state.soundWarning)) {
        val text = when (warning) {
            Warning.CameraBusy -> stringResource(R.string.warning_camera_busy)
            Warning.NoMicrophone -> stringResource(R.string.warning_microphone)
            is Warning.Camera -> stringResource(R.string.warning_camera, warning.code)
        }
        MessageCard(text, isWarning = true)
    }
    if (state.phase == Phase.RUNNING) {
        BatteryOptimizationTip(context)
    }
}

@Composable
private fun BatteryOptimizationTip(context: Context) {
    val power = remember(context) { context.getSystemService(PowerManager::class.java) }
    var ignoring by remember { mutableStateOf(power.isIgnoringBatteryOptimizations(context.packageName)) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, power, context) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) {
                ignoring = power.isIgnoringBatteryOptimizations(context.packageName)
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    if (!ignoring) {
        Card(
            Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(
                containerColor = MaterialTheme.colorScheme.surfaceVariant,
                contentColor = MaterialTheme.colorScheme.onSurfaceVariant,
            ),
        ) {
            Column(Modifier.padding(16.dp)) {
                Text(stringResource(R.string.battery_tip), style = MaterialTheme.typography.bodySmall)
                TextButton(onClick = { openBatteryOptimizationSettings(context) }) {
                    Text(stringResource(R.string.battery_settings))
                }
            }
        }
    }
}

private fun openBatteryOptimizationSettings(context: Context) {
    runCatching {
        context.startActivity(Intent(SystemSettings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
    }.onFailure { openAppSettings(context) }
}

private fun openAppSettings(context: Context) {
    val app = Uri.fromParts("package", context.packageName, null)
    try {
        context.startActivity(Intent(SystemSettings.ACTION_APPLICATION_DETAILS_SETTINGS, app))
    } catch (_: Exception) {
    }
}

@Composable
private fun MessageCard(
    text: String,
    isWarning: Boolean = false,
    action: @Composable () -> Unit = {},
) {
    Card(
        Modifier.fillMaxWidth(),
        colors = CardDefaults.cardColors(
            containerColor = if (isWarning) {
                MaterialTheme.colorScheme.surfaceVariant
            } else {
                MaterialTheme.colorScheme.errorContainer
            },
            contentColor = if (isWarning) {
                MaterialTheme.colorScheme.onSurfaceVariant
            } else {
                MaterialTheme.colorScheme.onErrorContainer
            },
        ),
    ) {
        Column(Modifier.padding(16.dp)) {
            Text(text)
            action()
        }
    }
}

/** Everything a viewer has to enter. */
@Composable
private fun ConnectionCard(
    settings: Settings,
    state: CameraState,
    host: String?,
    onQr: () -> Unit,
) {
    var showPassword by remember { mutableStateOf(false) }
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (state.phase == Phase.RUNNING) {
                val viewers = state.viewers
                Text(
                    if (viewers == 0) {
                        stringResource(R.string.no_viewers)
                    } else {
                        pluralStringResource(R.plurals.viewers, viewers, viewers)
                    },
                    style = MaterialTheme.typography.titleMedium,
                )
                if (state.talking) {
                    Text(
                        stringResource(R.string.someone_talks),
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
            }
            if (host == null) {
                Text(stringResource(R.string.no_network))
            } else {
                Detail(stringResource(R.string.address), streamAddress(host, settings.port)) {
                    IconButton(onClick = onQr) {
                        Symbol(R.drawable.ic_qr, stringResource(R.string.show_qr))
                    }
                }
            }
            Detail(stringResource(R.string.username), settings.username)
            Detail(
                stringResource(R.string.password),
                settings.password,
                shown = if (showPassword) settings.password else "••••••••",
                secret = true,
            ) {
                val stateText = stringResource(
                    if (showPassword) R.string.password_shown else R.string.password_hidden,
                )
                IconButton(
                    onClick = { showPassword = !showPassword },
                    modifier = Modifier.semantics { stateDescription = stateText },
                ) {
                    Symbol(R.drawable.ic_show, stringResource(R.string.show_password))
                }
            }
            if (settings.discovery && state.onvifPort != 0) {
                Text(
                    stringResource(R.string.onvif_note, settings.name, state.onvifPort),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun Detail(
    label: String,
    value: String,
    shown: String = value,
    secret: Boolean = false,
    action: @Composable () -> Unit = {},
) {
    val context = LocalContext.current
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(
                label,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(shown, fontFamily = FontFamily.Monospace)
        }
        action()
        IconButton(onClick = { copy(context, label, value, secret) }) {
            Symbol(R.drawable.ic_copy, stringResource(R.string.copy_item, label))
        }
    }
}

private fun copy(context: Context, label: String, value: String, secret: Boolean) {
    val clip = ClipData.newPlainText(label, value)
    if (secret && Build.VERSION.SDK_INT >= 33) {
        // Keeps the password out of the system's clipboard preview.
        clip.description.extras =
            PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
    }
    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
    if (Build.VERSION.SDK_INT < 33) {
        Toast.makeText(context, R.string.copied_to_clipboard, Toast.LENGTH_SHORT).show()
    }
}
